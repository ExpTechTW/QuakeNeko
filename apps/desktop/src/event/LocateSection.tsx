import { useEffect, useRef, useState } from "react"
import { CheckIcon, CopyIcon, MapPinIcon, Share2Icon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EventCommand, EventView } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { LOWER_BOUND, magnitudeLabel } from "@/monitor/format.ts"
import { useSection, useVelocityModels } from "@/state/config.ts"
import { usePrefsActions } from "@/state/prefs.ts"
import { useActions } from "@/state/provider.tsx"
import { stationOf } from "@/state/workspace.ts"
import { cn } from "cn"
import { ChoiceMenu, StaleBanner } from "./controls.tsx"
import {
  clockMs,
  depthErrorKm,
  depthHint,
  depthKm,
  depthMark,
  depthText,
  fixed,
  localStamp,
  originTime,
  preferredMagnitude,
  qualityText,
  signed,
} from "./format.ts"
import { MagnitudeWarning } from "./MagnitudeWarning.tsx"
import {
  arrivalRows,
  buildsTables,
  hasStationTerms,
  magnitudeWarnings,
  modelGroups,
  modelLabel,
  runningSection,
  staleBanners,
  type Section,
  type Translate,
} from "./panel.ts"
import { useFocusPick } from "./PicksSection.tsx"
import { useAutoLocateCountdown } from "./useAutoLocate.ts"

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

/**
 * The depth tile's second line: `±1.2 km` (ERZ); for a held depth where it
 * came from instead (`區域歷史深度`, `固定`, `手動固定`: it has no error);
 * for one from depth phases `深度相位 ±1.2 km`; or nothing.
 */
function depthTileSub(
  origin: Pick<
    NonNullable<EventView["origin"]>,
    "erz_km" | "depth_fixed" | "depth_source"
  >,
  t: Translate
): string | null {
  const mark = depthMark(origin.depth_fixed, origin.depth_source)
  if (origin.depth_fixed && mark) {
    return t(mark.short)
  }
  const erz = depthErrorKm(origin.erz_km, origin.depth_fixed)
  const error = erz === null ? null : `±${erz.toFixed(1)} km`
  if (mark) {
    return error === null ? t(mark.short) : `${t(mark.short)} ${error}`
  }
  return error
}

function qualityBadgeClass(quality: string | null): string {
  switch (quality) {
    case "A":
    case "B":
      return "border-live/40 bg-live/10 text-live"
    case "C":
      return "border-accent/40 bg-accent/10 text-accent"
    default:
      return "border-border bg-panel text-muted-foreground"
  }
}

/**
 * What the automatic locate really does (src/event/autoLocate.ts): `text`
 * (`5 秒後自動重新定位`) counting down to its deadline while the inputs
 * settle, `定位中…` with a spinner while the engine's locate job runs, else
 * nothing.
 */
function AutoLocateStatus({
  running,
  seconds,
  text,
  t,
}: {
  running: boolean
  seconds: number | null
  text: string
  t: Translate
}) {
  if (running) {
    return (
      <span
        data-auto-relocate="running"
        className="inline-flex shrink-0 items-center gap-1 text-micro text-accent"
      >
        <Spinner className="size-2.5 shrink-0" />
        <span>{t("event.auto_locating")}</span>
      </span>
    )
  }
  if (seconds === null) {
    return null
  }
  return (
    <span
      data-auto-relocate="waiting"
      className="shrink-0 text-micro text-accent tabular-nums"
    >
      {fill(text, { seconds: String(seconds) })}
    </span>
  )
}

/**
 * `挑選已變更，結果可能過時` after a pick edit, with what the automatic locate
 * really does (`AutoLocateStatus`). Nothing when the origin is not stale.
 */
export function OriginStaleBanner({
  event,
  t,
}: {
  event: EventView
  t: Translate
}) {
  const seconds = useAutoLocateCountdown()
  if (!staleBanners(event).origin) {
    return null
  }
  return (
    <StaleBanner data="origin" text={t("event.origin_stale")}>
      <AutoLocateStatus
        running={runningSection(event.pending) === "locate"}
        seconds={seconds}
        text={t("event.auto_relocate_in")}
        t={t}
      />
    </StaleBanner>
  )
}

/**
 * The first location of an event that has none yet (after the first picks
 * or an auto-pick), where 4 定位 would show it: `5 秒後自動定位` counting
 * down while the picks settle, `定位中…` with a spinner while the locate job
 * runs. Nothing otherwise, and nothing once the event has an origin.
 */
export function UnlocatedStatus({
  event,
  t,
}: {
  event: EventView
  t: Translate
}) {
  const seconds = useAutoLocateCountdown()
  const running = runningSection(event.pending) === "locate"
  if (event.origin !== null || (!running && seconds === null)) {
    return null
  }
  return (
    <div
      data-locate-unlocated
      className="flex min-w-0 items-center gap-2 rounded-[3px] border-l-2 border-accent bg-raised py-1 pr-1 pl-2"
    >
      <AutoLocateStatus
        running={running}
        seconds={seconds}
        text={t("event.auto_locate_in")}
        t={t}
      />
    </div>
  )
}

/**
 * Earthquake summary card whenever the event has an origin: big magnitude,
 * quality pill, quick map/copy/share buttons, time & epicenter, and 3
 * scannable KPI tiles (Depth, RMS/GAP, Phases). `showStale` adds the stale
 * banner (default: unless `readOnly`); the review inspector shows it in its
 * 4 定位 section instead.
 */
export function OriginHeroCard({
  event,
  t,
  readOnly = false,
  showStale = !readOnly,
}: {
  event: EventView
  t: Translate
  readOnly?: boolean
  showStale?: boolean
}) {
  const { offsetSeconds } = useTimeZone()
  const actions = useActions()
  const [copied, setCopied] = useState(false)
  const copyTimer = useRef(0)
  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

  const origin = event.origin
  if (!origin) {
    return null
  }
  const stale = staleBanners(event).origin
  const mag = preferredMagnitude(event.magnitudes)
  const canMap = Number.isFinite(origin.lat) && Number.isFinite(origin.lon)
  const qualityLabel = qualityText(origin)

  const copySummary = () => {
    if (!navigator.clipboard) {
      return
    }
    const parts = [
      originTime(origin.time, offsetSeconds),
      `${latText(origin.lat)} ${lonText(origin.lon)}`,
      fill(t("eventpanel.depth"), {
        depth: depthText(
          origin.depth_km,
          origin.depth_fixed,
          origin.depth_source,
          1,
          t
        ),
      }),
      ...(mag
        ? [magnitudeLabel(mag.value, mag.mag_type, mag.lower_bound === true)]
        : []),
      `RMS ${quantity(origin.rms, 3, " s")}`,
      fill(t("eventpanel.copy_phases"), {
        p: String(origin.n_p),
        s: String(origin.n_s),
        n: String(origin.n_stations),
      }),
      qualityLabel,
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
    <div
      data-origin-hero
      data-stale={stale ? "true" : "false"}
      className="mx-2 mt-2 flex shrink-0 flex-col gap-2 rounded-[5px] border bg-raised/45 p-2.5"
    >
      {/* Top row: Magnitude + Quality + Quick actions */}
      <div className="flex min-w-0 items-center gap-1.5">
        {mag ? (
          <div
            data-lower-bound={mag.lower_bound === true ? "true" : undefined}
            title={
              mag.lower_bound === true ? t("event.mag_lower_bound") : undefined
            }
            className="flex items-baseline gap-1 font-mono tabular-nums"
          >
            <span className="text-ui-sm font-medium text-muted-foreground">
              {mag.mag_type}
            </span>
            <span className="text-[18px] leading-none font-semibold text-foreground">
              {mag.lower_bound === true ? LOWER_BOUND : ""}
              {mag.value.toFixed(1)}
            </span>
          </div>
        ) : (
          <span className="text-ui font-medium text-muted-foreground">
            {t("eventpanel.no_magnitude_yet")}
          </span>
        )}
        <MagnitudeWarning warnings={magnitudeWarnings(mag)} t={t} />
        <span
          title={t("inspector.quality")}
          className={cn(
            "inline-flex h-[18px] shrink-0 items-center rounded-[3px] border px-1.5 font-mono text-micro font-medium",
            qualityBadgeClass(origin.quality)
          )}
        >
          {qualityLabel}
        </span>
        <div className="ml-auto flex shrink-0 items-center gap-0.5">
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
              <MapPinIcon className="size-3.5" />
            </Button>
          ) : null}
          <Button
            data-ui="control"
            data-origin-copy
            size="icon-xs"
            variant="ghost"
            aria-label={t("inspector.copy_summary")}
            title={copied ? t("inspector.copied") : t("inspector.copy_summary")}
            onClick={copySummary}
          >
            {copied ? (
              <CheckIcon className="size-3.5 text-ok" />
            ) : (
              <CopyIcon className="size-3.5" />
            )}
          </Button>
          <Button
            data-ui="control"
            data-event-share
            size="xs"
            variant="secondary"
            className="h-[calc(var(--control-h)-2px)] gap-1 px-1.5 text-ui-sm"
            title={t("share.button")}
            onClick={() => actions.openModal({ kind: "share_report" })}
          >
            <Share2Icon className="size-3" />
            <span>{t("share.button_short")}</span>
          </Button>
        </div>
      </div>

      {/* Origin time & coordinates */}
      <div
        className={cn(
          "flex flex-col gap-0.5 font-mono text-ui-sm tabular-nums select-text",
          stale && "opacity-60"
        )}
      >
        <div className="truncate text-foreground">
          {originTime(origin.time, offsetSeconds)}
        </div>
        <div className="truncate text-muted-foreground">
          {latText(origin.lat)}
          {"  "}
          {lonText(origin.lon)}
        </div>
      </div>

      {/* 3 scannable KPI tiles */}
      <div
        className={cn(
          "grid grid-cols-3 gap-1.5 border-t border-border/60 pt-2",
          stale && "opacity-60"
        )}
      >
        <MetricTile
          label={t("inspector.depth")}
          title={depthHint(
            origin.depth_fixed,
            origin.depth_source,
            t,
            origin.depth_phases
          )}
          value={depthKm(origin.depth_km, origin.depth_fixed, 1)}
          sub={depthTileSub(origin, t)}
        />
        <MetricTile
          label="RMS"
          title={t("inspector.rms")}
          value={quantity(origin.rms, 3, " s")}
          sub={
            origin.gap_deg !== null && Number.isFinite(origin.gap_deg)
              ? `GAP ${Math.round(origin.gap_deg)}°`
              : null
          }
        />
        <MetricTile
          label={t("inspector.phases")}
          value={`${origin.n_p}P / ${origin.n_s}S`}
          sub={`${origin.n_stations} ${t("event.col_station")}`}
        />
      </div>

      {/* Warnings & catalog comparison */}
      {origin.unreliable ? (
        <p
          data-ui="label"
          data-origin-warning
          className="rounded-[3px] border border-danger/40 bg-danger/10 px-2 py-1 text-ui-sm break-words text-danger"
        >
          {origin.rms !== null && origin.rms > 3
            ? t("inspector.unreliable_rms")
            : t("inspector.unreliable_errors")}
        </p>
      ) : null}

      {showStale ? <OriginStaleBanner event={event} t={t} /> : null}

      {event.reference ? <ReferenceBadge event={event} t={t} /> : null}
    </div>
  )
}

function MetricTile({
  label,
  title,
  value,
  sub,
}: {
  label: string
  title?: string
  value: string
  sub: string | null
}) {
  return (
    <div
      title={title}
      className="flex min-w-0 flex-col rounded-[4px] bg-panel/80 px-2 py-1"
    >
      <span className="truncate text-micro text-muted-foreground">{label}</span>
      <span className="truncate font-mono text-ui font-medium text-foreground tabular-nums">
        {value}
      </span>
      {sub ? (
        <span className="truncate font-mono text-micro text-muted-foreground tabular-nums">
          {sub}
        </span>
      ) : null}
    </div>
  )
}

function ReferenceBadge({ event, t }: { event: EventView; t: Translate }) {
  const { offsetSeconds } = useTimeZone()
  const reference = event.reference
  if (!reference) {
    return null
  }
  const parts = [
    magnitudeLabel(reference.magnitude, reference.mag_type),
    localStamp(reference.time, offsetSeconds).slice(11),
    reference.place,
  ]
  if (reference.depth_km !== null && Number.isFinite(reference.depth_km)) {
    parts.push(
      fill(t("eventpanel.depth"), {
        depth: depthText(reference.depth_km, false, "free", 0, t),
      })
    )
  }
  const text = `${t("eventpanel.reference")} ${parts.join(" · ")}`
  return (
    <p
      data-reference={reference.catalog_id}
      title={text}
      className="truncate border-t border-border/50 pt-1.5 text-micro text-muted-foreground"
    >
      {text}
    </p>
  )
}

/**
 * Detailed locator parameters + solver settings cards. Preserves every
 * technical field (ERH, ERZ, GAP, DMIN, phases, stations, quality, model,
 * station terms, 3-D travel-time tables). `showDetails` and `showSolver`
 * pick the cards: the review inspector puts the settings above its
 * 重新定位 and the details below.
 */
export function LocateDetailsCard({
  event,
  t,
  showDetails = true,
  showSolver = true,
  send,
}: {
  event: EventView
  t: Translate
  showDetails?: boolean
  showSolver?: boolean
  send: (section: Section, cmd: EventCommand) => void
}) {
  // The engine keeps them for every window (docs/STATE.md P12).
  const { model, station_terms: stationTerms } = useSection("locate")
  const models = useVelocityModels()
  const prefs = usePrefsActions()
  const locked = event.pending !== null
  const terms = hasStationTerms(model, models)
  const origin = event.origin
  const stale = staleBanners(event).origin

  const pairs: { label: string; title?: string; value: string }[] = origin
    ? [
        {
          label: "ERH",
          title: t("inspector.erh"),
          value: quantity(origin.erh_km, 2, " km"),
        },
        {
          label: "ERZ",
          title:
            (origin.depth_fixed
              ? depthHint(
                  origin.depth_fixed,
                  origin.depth_source,
                  t,
                  origin.depth_phases
                )
              : undefined) ?? t("inspector.erz"),
          value: origin.depth_fixed
            ? t("eventpanel.depth_fixed_short")
            : quantity(
                depthErrorKm(origin.erz_km, origin.depth_fixed),
                2,
                " km"
              ),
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
          value: modelLabel(origin.velocity_model, models, t),
        },
      ]
    : []

  return (
    <>
      {origin && showDetails ? (
        <section className="flex flex-col gap-1.5 rounded-[5px] border bg-panel p-2.5">
          <SectionLabel as="h3">{t("eventpanel.details")}</SectionLabel>
          <dl
            data-origin
            data-stale={stale ? "true" : "false"}
            className={cn(
              "grid min-w-0 grid-cols-2 gap-x-3 gap-y-1.5",
              stale && "opacity-60"
            )}
          >
            {pairs.map((item) => (
              <div
                key={item.label}
                className="flex min-w-0 items-baseline justify-between gap-2 border-b border-border/40 pb-1 last:border-b-0"
              >
                <dt
                  title={item.title}
                  className="shrink-0 text-ui-sm text-muted-foreground"
                >
                  {item.label}
                </dt>
                <dd
                  title={item.value}
                  className="min-w-0 truncate font-mono text-ui-sm text-foreground tabular-nums select-text"
                >
                  {item.value}
                </dd>
              </div>
            ))}
          </dl>
        </section>
      ) : null}

      {showSolver ? (
        <section className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5">
          <SectionLabel as="h3">{t("eventpanel.settings")}</SectionLabel>
          <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1.5">
            <span className="shrink-0 text-ui-sm text-muted-foreground">
              {t("inspector.model")}
            </span>
            <ChoiceMenu
              data="model"
              value={model}
              groups={modelGroups(models, t)}
              disabled={locked}
              onChange={(value) => void prefs.setLocate({ model: value })}
            />
            {terms ? (
              <label
                data-ui="control"
                className="ml-auto flex shrink-0 items-center gap-1 text-ui-sm"
              >
                <input
                  type="checkbox"
                  data-station-terms
                  className="size-3 accent-[var(--accent)]"
                  checked={stationTerms}
                  disabled={locked}
                  onChange={(change) =>
                    void prefs.setLocate({
                      station_terms: change.target.checked,
                    })
                  }
                />
                {t("inspector.station_terms")}
              </label>
            ) : null}
          </div>
          {buildsTables(model, models) ? (
            <TablesLine
              event={event}
              t={t}
              locked={locked}
              onBuild={() => send("locate", { type: "build_tables3d" })}
            />
          ) : null}
        </section>
      ) : null}
    </>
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
  const allReady =
    tables.requested > 0 &&
    tables.ready === tables.requested &&
    tables.failed === 0 &&
    !building
  const showBuildButton = !building && !allReady
  return (
    <div data-tables className="flex min-w-0 items-center gap-1.5">
      {building ? (
        <Spinner className="size-3 shrink-0 text-muted-foreground" />
      ) : allReady ? (
        <CheckIcon className="size-3 shrink-0 text-ok" />
      ) : null}
      <p data-ui="label" className="min-w-0 flex-1 text-ui-sm break-words">
        {tables.requested > 0 ? (
          <span className={allReady ? "text-muted-foreground" : undefined}>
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
      {showBuildButton ? (
        <Button
          data-ui="control"
          data-action="build-tables"
          size="xs"
          variant="outline"
          disabled={locked}
          title={locked ? t("event.busy") : t("inspector.build_tables")}
          onClick={onBuild}
        >
          {t("event.tables_build")}
        </Button>
      ) : null}
    </div>
  )
}

/** The arrivals table (the review inspector's 4 定位, the live card's 到時). */
export function ArrivalTableView({
  event,
  t,
}: {
  event: EventView
  t: Translate
}) {
  const { offsetSeconds } = useTimeZone()
  const focus = useFocusPick()
  const stale = staleBanners(event).origin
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

  if (rows.length === 0) {
    return (
      <p className="px-3 py-6 text-center text-ui-sm text-muted-foreground">
        {t("event.locate_first")}
      </p>
    )
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-1.5 py-1" data-scroll>
      <table
        data-arrivals
        className={cn(
          "w-full table-fixed border-collapse font-mono text-ui-sm tabular-nums",
          stale && "opacity-60"
        )}
      >
        <colgroup>
          <col />
          <col className="w-[24px]" />
          <col className="w-[92px]" />
          <col className="w-[42px]" />
          <col className="w-[30px]" />
          <col className="w-[44px]" />
          <col className="w-[34px]" />
        </colgroup>
        <thead className="sticky top-0 z-10 bg-panel">
          <tr className="h-6 border-b font-sans text-micro text-muted-foreground">
            <th className="truncate px-1 text-left font-normal">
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
            <th className="truncate px-1 text-right font-normal">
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
                "h-(--list-row) cursor-pointer border-b border-border/30 hover:bg-raised",
                !row.used && "text-muted-foreground"
              )}
              onClick={() => focusArrival(row)}
            >
              <td className="truncate px-1">
                {row.code}
                <span className="ml-0.5 text-muted-foreground">
                  {row.component}
                </span>
              </td>
              <td
                className={cn(
                  "font-semibold",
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
              <td className="truncate px-1 text-right">
                {fixed(row.weight, 2)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}
