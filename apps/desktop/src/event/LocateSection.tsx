import { Fragment, useEffect, useRef, useState } from "react"
import { CheckIcon, CopyIcon, MapPinIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EventCommand, EventView, MessageView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { useActions, useWorkspace } from "@/state/provider.tsx"
import { stationOf } from "@/state/workspace.ts"
import { cn } from "cn"
import {
  ActionButton,
  ChoiceMenu,
  MessageLine,
  PanelSection,
  ReasonLine,
  StaleBanner,
} from "./controls.tsx"
import {
  clockMs,
  fixed,
  originTime,
  preferredMagnitude,
  qualityText,
  signed,
} from "./format.ts"
import { useFocusPick } from "./PicksSection.tsx"
import {
  arrivalRows,
  disabledReason,
  hasStationTerms,
  modelLabel,
  MODELS,
  originSummary,
  runningSection,
  staleBanners,
  TABLE_MODEL,
  type Section,
  type Translate,
} from "./panel.ts"

/** 2 定位: model, station terms, 3-D tables, Locate, the origin and its arrivals. */
export function LocateSection({
  event,
  t,
  open,
  primary,
  message,
  send,
}: {
  event: EventView
  t: Translate
  open: boolean
  primary: boolean
  message: MessageView | null
  send: (section: Section, cmd: EventCommand) => void
}) {
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const prefs = useWorkspace((state) => state.prefs)
  const [copied, setCopied] = useState(false)
  const copyTimer = useRef(0)
  useEffect(() => () => window.clearTimeout(copyTimer.current), [])
  const locked = event.pending !== null
  const terms = hasStationTerms(prefs.model)
  const stale = staleBanners(event).origin
  const reason = disabledReason(
    "locate",
    event.pending,
    event.prerequisites.locate,
    t
  )
  const disabled = locked || event.prerequisites.locate !== null
  const locate = () =>
    send("locate", {
      type: "locate",
      model: prefs.model,
      station_terms: terms && prefs.stationTerms,
    })
  const running = runningSection(event.pending) === "locate"
  const origin = event.origin
  const canMap =
    origin !== null &&
    Number.isFinite(origin.lat) &&
    Number.isFinite(origin.lon)

  const copySummary = () => {
    if (!origin || !navigator.clipboard) {
      return
    }
    const mag = preferredMagnitude(event.magnitudes)
    const parts = [
      originTime(origin.time, offsetSeconds),
      `${latText(origin.lat)} ${lonText(origin.lon)}`,
      `Depth ${quantity(origin.depth_km, 1, " km")}`,
      ...(mag ? [`${mag.mag_type} ${mag.value.toFixed(1)}`] : []),
      `RMS ${quantity(origin.rms, 3, " s")}`,
      `${origin.n_p}P/${origin.n_s}S (${origin.n_stations} sta)`,
      qualityText(origin),
    ]
    void navigator.clipboard
      .writeText(parts.join(" · "))
      .then(() => {
        setCopied(true)
        window.clearTimeout(copyTimer.current)
        copyTimer.current = window.setTimeout(() => setCopied(false), 1500)
      })
      .catch(() => undefined)
  }

  return (
    <PanelSection
      id="locate"
      index={2}
      title={t("inspector.step_locate")}
      open={open}
      summary={open ? null : originSummary(event.origin, t)}
      onToggle={() => actions.setEventPanel({ open: { locate: !open } })}
    >
      <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
        <span className="shrink-0 text-muted-foreground">
          {t("inspector.model")}
        </span>
        <ChoiceMenu
          data="model"
          value={prefs.model}
          choices={MODELS}
          disabled={locked}
          onChange={(value) => actions.setPrefs({ model: value })}
        />
        {terms ? (
          <label data-ui="control" className="flex shrink-0 items-center gap-1">
            <input
              type="checkbox"
              data-station-terms
              className="size-3 accent-[var(--accent)]"
              checked={prefs.stationTerms}
              disabled={locked}
              onChange={(change) =>
                actions.setPrefs({ stationTerms: change.target.checked })
              }
            />
            {t("inspector.station_terms")}
          </label>
        ) : null}
      </div>
      {prefs.model === TABLE_MODEL ? (
        <TablesLine
          event={event}
          t={t}
          locked={locked}
          onBuild={() => send("locate", { type: "build_tables3d" })}
        />
      ) : null}
      <div className="flex items-center gap-1">
        <ActionButton
          data="locate"
          label={t("inspector.run_locate")}
          primary={primary && !stale}
          running={running}
          disabled={disabled}
          reason={reason}
          onClick={locate}
        />
        {origin ? (
          <div className="ml-auto flex items-center gap-0.5">
            {canMap ? (
              <Button
                data-ui="control"
                data-origin-map
                size="icon-xs"
                variant="ghost"
                aria-label={t("inspector.show_on_map")}
                title={t("inspector.show_on_map")}
                onClick={() =>
                  actions.showOnMap({
                    lat: origin.lat as number,
                    lon: origin.lon as number,
                  })
                }
              >
                <MapPinIcon className="size-3" />
              </Button>
            ) : null}
            <Button
              data-ui="control"
              data-origin-copy
              size="icon-xs"
              variant="ghost"
              aria-label={t("inspector.copy_summary")}
              title={
                copied ? t("inspector.copied") : t("inspector.copy_summary")
              }
              onClick={copySummary}
            >
              {copied ? (
                <CheckIcon className="size-3 text-ok" />
              ) : (
                <CopyIcon className="size-3" />
              )}
            </Button>
          </div>
        ) : null}
      </div>
      <ReasonLine data="locate" reason={disabled ? reason : null} />
      <MessageLine message={message} t={t} />
      {stale ? (
        <StaleBanner data="origin" text={t("event.origin_stale")}>
          <ActionButton
            data="relocate"
            label={t("event.relocate")}
            primary={primary}
            disabled={disabled}
            reason={reason}
            onClick={locate}
          />
        </StaleBanner>
      ) : null}
      {event.origin?.unreliable ? (
        <p
          data-ui="label"
          data-origin-warning
          className="text-[11px] break-words text-danger"
        >
          {event.origin.rms !== null && event.origin.rms > 3
            ? t("inspector.unreliable_rms")
            : t("inspector.unreliable_errors")}
        </p>
      ) : null}
      {event.origin ? <OriginGrid event={event} t={t} stale={stale} /> : null}
      {event.origin && event.origin.arrivals.length > 0 ? (
        <ArrivalTable event={event} t={t} stale={stale} />
      ) : null}
    </PanelSection>
  )
}

function TablesLine({
  event,
  t,
  locked,
  onBuild,
}: {
  event: EventView
  t: Translate
  locked: boolean
  onBuild: () => void
}) {
  const tables = event.tables
  const building = tables.pending + tables.building > 0
  return (
    <div data-tables className="flex min-w-0 items-center gap-1.5">
      <p data-ui="label" className="min-w-0 flex-1 text-[11px] break-words">
        {tables.requested > 0 ? (
          <span>
            {fill(t("inspector.tables_progress"), {
              ready: String(tables.ready),
              requested: String(tables.requested),
            })}
          </span>
        ) : (
          <span className="text-muted-foreground">
            {t("inspector.tables_needed")}
          </span>
        )}
        {tables.failed > 0 ? (
          <span className="text-danger">
            {" · "}
            {fill(t("inspector.tables_failed"), {
              failed: String(tables.failed),
            })}
          </span>
        ) : null}
      </p>
      <Button
        data-ui="control"
        data-action="build-tables"
        size="xs"
        variant="outline"
        disabled={locked || building}
        title={locked ? t("event.busy") : t("inspector.build_tables")}
        onClick={onBuild}
      >
        {building ? <Spinner /> : null}
        {t("event.tables_build")}
      </Button>
    </div>
  )
}

function latText(value: number | null): string {
  if (value === null || !Number.isFinite(value)) {
    return "—"
  }
  return `${Math.abs(value).toFixed(4)}°${value < 0 ? "S" : "N"}`
}

function lonText(value: number | null): string {
  if (value === null || !Number.isFinite(value)) {
    return "—"
  }
  return `${Math.abs(value).toFixed(4)}°${value < 0 ? "W" : "E"}`
}

function quantity(value: number | null, digits: number, unit: string): string {
  const text = fixed(value, digits)
  return text === "—" ? text : `${text}${unit}`
}

function OriginGrid({
  event,
  t,
  stale,
}: {
  event: EventView
  t: Translate
  stale: boolean
}) {
  const { offsetSeconds } = useTimeZone()
  const origin = event.origin
  if (!origin) {
    return null
  }
  const wide: { label: string; value: string }[] = [
    {
      label: t("inspector.origin_time"),
      value: originTime(origin.time, offsetSeconds),
    },
    {
      label: t("inspector.lat_lon"),
      value: `${latText(origin.lat)}  ${lonText(origin.lon)}`,
    },
  ]
  const pairs: { label: string; title?: string; value: string }[] = [
    { label: t("inspector.depth"), value: quantity(origin.depth_km, 1, " km") },
    {
      label: "RMS",
      title: t("inspector.rms"),
      value: quantity(origin.rms, 3, " s"),
    },
    {
      label: "ERH",
      title: t("inspector.erh"),
      value: quantity(origin.erh_km, 2, " km"),
    },
    {
      label: "ERZ",
      title: t("inspector.erz"),
      value: quantity(origin.erz_km, 2, " km"),
    },
    {
      label: "GAP",
      title: t("inspector.gap"),
      value: quantity(origin.gap_deg, 0, "°"),
    },
    {
      label: "DMIN",
      title: t("inspector.dmin"),
      value: quantity(origin.dmin_km, 1, " km"),
    },
    {
      label: t("inspector.phases"),
      value: `${origin.n_p} P / ${origin.n_s} S`,
    },
    { label: t("inspector.stations"), value: String(origin.n_stations) },
    { label: t("inspector.quality"), value: qualityText(origin) },
    {
      label: t("inspector.velocity_model"),
      value: modelLabel(origin.velocity_model),
    },
  ]
  return (
    <dl
      data-origin
      data-stale={stale ? "true" : "false"}
      className={cn(
        "grid min-w-0 grid-cols-[auto_minmax(0,1fr)_auto_minmax(0,1fr)] items-baseline gap-x-2 gap-y-0.5 pt-0.5",
        stale && "opacity-60"
      )}
    >
      {wide.map((item) => (
        <Fragment key={item.label}>
          <dt className="whitespace-nowrap text-muted-foreground">
            {item.label}
          </dt>
          <dd
            title={item.value}
            className="col-span-3 min-w-0 truncate font-mono tabular-nums select-text"
          >
            {item.value}
          </dd>
        </Fragment>
      ))}
      {pairs.map((item) => (
        <Fragment key={item.label}>
          <dt
            title={item.title}
            className="whitespace-nowrap text-muted-foreground"
          >
            {item.label}
          </dt>
          <dd
            title={item.value}
            className="min-w-0 truncate font-mono tabular-nums select-text"
          >
            {item.value}
          </dd>
        </Fragment>
      ))}
    </dl>
  )
}

function ArrivalTable({
  event,
  t,
  stale,
}: {
  event: EventView
  t: Translate
  stale: boolean
}) {
  const { offsetSeconds } = useTimeZone()
  const focus = useFocusPick()
  const rows = arrivalRows(event)
  const focusArrival = (row: (typeof rows)[number]) => {
    const nslc = row.key.split("\t")[0] ?? ""
    const pick =
      event.picks.find(
        (item) =>
          item.phase === row.phase &&
          (item.nslc === nslc || stationOf(item.nslc) === stationOf(nslc))
      ) ?? null
    if (pick) {
      focus(pick)
    } else if (nslc && row.time !== null && Number.isFinite(row.time)) {
      focus({ id: "", nslc, time: row.time })
    }
  }
  return (
    <div className="flex min-w-0 flex-col gap-0.5 pt-1">
      <h4 className="text-[11px] text-muted-foreground">
        {t("inspector.arrivals")}
      </h4>
      <table
        data-arrivals
        className={cn(
          "w-full table-fixed border-collapse font-mono text-[11px] tabular-nums",
          stale && "opacity-60"
        )}
      >
        <colgroup>
          <col />
          <col className="w-[14px]" />
          <col className="w-[94px]" />
          <col className="w-[42px]" />
          <col className="w-[30px]" />
          <col className="w-[44px]" />
          <col className="w-[34px]" />
        </colgroup>
        <thead>
          <tr className="h-5 font-sans text-muted-foreground">
            <th className="truncate pr-1 text-left font-normal">
              {t("event.col_station")}
            </th>
            <th className="truncate text-left font-normal">
              {t("event.col_phase")}
            </th>
            <th className="truncate px-1 text-left font-normal">
              {t("event.col_time")}
            </th>
            <th className="truncate pl-1 text-right font-normal">
              {t("event.col_distance")}
            </th>
            <th className="truncate pl-1 text-right font-normal">
              {t("event.col_azimuth")}
            </th>
            <th className="truncate pl-1 text-right font-normal">
              {t("event.col_residual")}
            </th>
            <th className="truncate pl-1 text-right font-normal">
              {t("event.col_weight")}
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr
              key={row.key}
              data-arrival={row.key}
              data-used={row.used ? "true" : "false"}
              title={row.key.split("\t")[0]}
              className={cn(
                "h-5 cursor-pointer hover:bg-raised",
                !row.used && "text-dim"
              )}
              onClick={() => focusArrival(row)}
            >
              <td className="truncate pr-1">
                {row.code}
                <span className="ml-0.5 text-dim">{row.component}</span>
              </td>
              <td
                className={cn(
                  row.used && row.phase === "P" && "text-phase-p",
                  row.used && row.phase === "S" && "text-phase-s"
                )}
              >
                {row.phase}
              </td>
              <td className="truncate px-1">
                {clockMs(row.time, offsetSeconds)}
              </td>
              <td className="truncate pl-1 text-right">
                {fixed(row.distance_km, 1)}
              </td>
              <td className="truncate pl-1 text-right">
                {fixed(row.azimuth, 0)}
              </td>
              <td className="truncate pl-1 text-right">
                {signed(row.residual, 2)}
              </td>
              <td className="truncate pl-1 text-right">
                {fixed(row.weight, 2)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}
