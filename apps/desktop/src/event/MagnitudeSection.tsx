import type {
  CmtFitView,
  CmtView,
  EventView,
  MagnitudeDiagnosticView,
  WphaseView,
} from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { cn } from "cn"
import { StatusIcon } from "@/components/StatusIcon.tsx"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { Beachball, principalAxes } from "./Beachball.tsx"
import {
  ccLevel,
  ccText,
  distanceText,
  fitPeak,
  fitPolyline,
  scaleBarSeconds,
  sharedWindowS,
  shiftText,
} from "./cmtFit.ts"
import { StaleBanner } from "./controls.tsx"
import { fixed, preferredMagnitude } from "./format.ts"
import { MagnitudeWarning } from "./MagnitudeWarning.tsx"
import {
  magnitudeDiagnosticText,
  magnitudeNotes,
  magnitudeOutOfRegion,
  magnitudeValueText,
  magnitudeValueTip,
  magnitudeWarnings,
  staleBanners,
  type Translate,
} from "./panel.ts"

const CANONICAL_MAG_TYPES = [
  "ML",
  "ML*",
  "Mw",
  "Mw*",
  "Mpd",
  "Md",
  "Mj",
  "mb",
  "mB_BB",
  "Ms_20",
  "Ms_BB",
  "Mww",
  "Mwp",
  "Mwpd",
] as const

/** A row's tooltip explaining how the scale is measured, where it needs one. */
const MAG_NOTE_KEY: Partial<Record<string, string>> = {
  Md: "event.mag_md_note",
  Mj: "event.mag_mj_note",
  mb: "event.mag_mb_note",
  mB_BB: "event.mag_mb_bb_note",
  Ms_20: "event.mag_ms_20_note",
  Ms_BB: "event.mag_ms_bb_note",
  Mww: "event.mag_mww_note",
  Mwp: "event.mag_mwp_note",
  Mwpd: "event.mag_mwpd_note",
}

/** The W-phase moment magnitude's name, as the engine's rows call it. */
const MWW = "Mww"
const CMT_COMP_LABELS = ["N", "E", "Z"] as const

function cmtUnavailableReason(event: EventView, t: Translate): string {
  if (!event.origin) {
    return t("event.cmt_reason_no_origin")
  }
  const diag = (event.magnitude_diagnostics ?? []).find(
    (d) => d.mag_type === "Mw*"
  )
  if (diag) {
    return magnitudeDiagnosticText(diag, t)
  }
  return t("event.cmt_reason_not_run")
}

/**
 * Magnitudes table (ML, ML*, Mw, Mw*, Mpd, Md, Mj, mb, mB_BB, Ms_20, Ms_BB,
 * Mww, Mwp, Mwpd)
 * rendered inside the Overview sub-tab once located. Lists every canonical
 * magnitude scale and explains why uncomputed scales were skipped; a time
 * in a reason (Mww's records too short) is in the display zone
 * `offsetSeconds` east of UTC (UTC when not given).
 */
export function MagnitudeCard({
  event,
  t,
  offsetSeconds = 0,
}: {
  event: EventView
  t: Translate
  offsetSeconds?: number
}) {
  const stale = staleBanners(event).magnitudes
  const preferred = preferredMagnitude(event.magnitudes)
  const diagnostics = event.magnitude_diagnostics ?? []
  const hasContent =
    event.origin !== null ||
    event.magnitudes.length > 0 ||
    diagnostics.length > 0 ||
    event.cmt !== null

  if (!hasContent && !stale) {
    return null
  }

  const magByType = new Map<string, EventView["magnitudes"][number]>()
  const extras: EventView["magnitudes"][number][] = []
  for (const mag of event.magnitudes) {
    if (
      (CANONICAL_MAG_TYPES as readonly string[]).includes(mag.mag_type) &&
      !magByType.has(mag.mag_type)
    ) {
      magByType.set(mag.mag_type, mag)
    } else {
      extras.push(mag)
    }
  }
  const diagByType = new Map<string, MagnitudeDiagnosticView>()
  for (const diag of diagnostics) {
    diagByType.set(diag.mag_type, diag)
  }

  const hasMd = magByType.has("Md")
  const missingResponse = diagnostics.some((d) => d.reason === "no_response")
  const notes = magnitudeNotes(event.magnitudes)

  return (
    <section className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5">
      <SectionLabel as="h3">{t("inspector.step_magnitude")}</SectionLabel>
      {stale ? (
        <StaleBanner data="magnitudes" text={t("event.magnitudes_stale")} />
      ) : null}
      <table
        data-magnitudes
        className={cn(
          "w-full table-fixed border-collapse font-mono text-ui-sm tabular-nums",
          stale && "opacity-60"
        )}
      >
        <colgroup>
          <col className="w-[46px]" />
          <col />
          <col className="w-[48px]" />
          <col className="w-[42px]" />
        </colgroup>
        <thead>
          <tr className="h-5 border-b font-sans text-micro text-muted-foreground">
            <th className="truncate text-left font-normal">
              {t("event.col_type")}
            </th>
            <th className="truncate text-right font-normal">
              {t("event.col_value")}
            </th>
            <th className="truncate text-right font-normal">±</th>
            <th className="truncate text-right font-normal">
              {t("event.col_stations")}
            </th>
          </tr>
        </thead>
        <tbody>
          {CANONICAL_MAG_TYPES.map((magType) => {
            const magnitude = magByType.get(magType)
            if (magnitude && magnitude.value !== null) {
              const isPreferred = magnitude === preferred
              return (
                <tr
                  key={magType}
                  data-magnitude={magnitude.mag_type}
                  title={noteTitle(magType, t)}
                  className={cn(
                    "h-(--list-row) border-b border-border/30 last:border-b-0",
                    isPreferred && "font-semibold text-foreground"
                  )}
                >
                  <td className="truncate">{magnitude.mag_type}</td>
                  <MagnitudeValue magnitude={magnitude} t={t} />
                  <td className="truncate text-right text-muted-foreground">
                    {fixed(magnitude.uncertainty, 2)}
                  </td>
                  <td className="truncate text-right text-muted-foreground">
                    {magnitude.n_used}
                  </td>
                </tr>
              )
            }
            const reason = magnitudeDiagnosticText(
              diagByType.get(magType),
              t,
              offsetSeconds
            )
            return (
              <tr
                key={magType}
                data-magnitude-missing={magType}
                className="h-(--list-row) border-b border-border/30 last:border-b-0"
              >
                <td className="truncate text-muted-foreground/70">{magType}</td>
                <td
                  colSpan={3}
                  title={reason}
                  className="truncate text-right font-sans text-micro text-muted-foreground/80"
                >
                  {reason}
                </td>
              </tr>
            )
          })}
          {extras.map((magnitude, index) => {
            const isPreferred = magnitude === preferred
            return (
              <tr
                key={`${magnitude.mag_type}-${index}`}
                data-magnitude={magnitude.mag_type}
                className={cn(
                  "h-(--list-row) border-b border-border/30 last:border-b-0",
                  isPreferred && "font-semibold text-foreground"
                )}
              >
                <td className="truncate">{magnitude.mag_type}</td>
                <MagnitudeValue magnitude={magnitude} t={t} />
                <td className="truncate text-right text-muted-foreground">
                  {fixed(magnitude.uncertainty, 2)}
                </td>
                <td className="truncate text-right text-muted-foreground">
                  {magnitude.n_used}
                </td>
              </tr>
            )
          })}
        </tbody>
      </table>
      {notes.lowerBound ? (
        <p
          data-magnitude-note="lower-bound"
          className="text-micro leading-snug text-muted-foreground"
        >
          {t("event.mag_lower_bound_note")}
        </p>
      ) : null}
      {notes.warning ? (
        <p
          data-magnitude-note="warning"
          className="flex items-center gap-1 text-micro leading-snug text-muted-foreground"
        >
          <StatusIcon level="warn" />
          {t("event.mag_warning_note")}
        </p>
      ) : null}
      {notes.outOfRegion ? (
        <p
          data-magnitude-note="out-of-region"
          className="text-micro leading-snug text-warn"
        >
          {t("event.mag_out_of_region")}
        </p>
      ) : null}
      {notes.mjOutOfRegion ? (
        <p
          data-magnitude-note="mj-out-of-region"
          className="text-micro leading-snug text-warn"
        >
          {t("event.mag_out_of_region_mj")}
        </p>
      ) : null}
      {notes.deepSource ? (
        <p
          data-magnitude-note="deep-source"
          className="text-micro leading-snug text-muted-foreground"
        >
          {t("event.mag_deep_source")}
        </p>
      ) : null}
      {hasMd && missingResponse ? (
        <p className="text-micro leading-snug text-muted-foreground">
          {t("event.mag_md_note")}
        </p>
      ) : null}
    </section>
  )
}

/** The explanatory tooltip of a scale's row (Md, Mj, the teleseismic ones), or none. */
function noteTitle(magType: string, t: Translate): string | undefined {
  const key = MAG_NOTE_KEY[magType]
  return key === undefined ? undefined : t(key)
}

/**
 * A magnitude's value cell, two decimals: `≥6.58` for a lower bound, its
 * tooltip saying why; an ML / ML* / Mj outside its calibration region is
 * marked and says so. A value that may be inaccurate has a ⚠ before it
 * (the numbers stay aligned), whose tooltip lists the reasons.
 */
function MagnitudeValue({
  magnitude,
  t,
}: {
  magnitude: EventView["magnitudes"][number]
  t: Translate
}) {
  const tip = magnitudeValueTip(magnitude, t)
  const outOfRegion = magnitudeOutOfRegion(magnitude)
  const warnings = magnitudeWarnings(magnitude)
  return (
    <td
      data-lower-bound={magnitude.lower_bound === true ? "true" : undefined}
      data-out-of-region={outOfRegion ? "true" : undefined}
      data-warning={warnings.length > 0 ? "true" : undefined}
      title={tip ?? undefined}
      className={cn("truncate text-right", outOfRegion && "text-warn")}
    >
      <MagnitudeWarning
        warnings={warnings}
        t={t}
        className="mr-1 align-middle"
      />
      {magnitudeValueText(magnitude)}
    </td>
  )
}

/**
 * Always-visible Focal Mechanism card: the regional CMT (beachball, nodal
 * planes, P and T axes), and the W-phase solution (Mww) under it, or in its
 * place when there is no CMT. Without either it says why the CMT is
 * missing.
 */
export function FocalMechanismCard({
  event,
  t,
}: {
  event: EventView
  t: Translate
}) {
  const stale = staleBanners(event).magnitudes
  const cmt = event.cmt ?? null
  const wphase = event.wphase ?? null

  return (
    <section
      data-focal-mechanism-card
      className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5"
    >
      <div className="flex items-center justify-between gap-2">
        <SectionLabel as="h3">{t("event.focal_mechanism_title")}</SectionLabel>
        {cmt ? (
          <span className="rounded-[2px] border px-1 font-mono text-micro text-muted-foreground">
            {t("event.cmt_quality")} {cmt.quality}
          </span>
        ) : null}
      </div>
      {cmt ? (
        <div
          data-cmt-card
          className={cn(
            "flex items-center gap-2.5 rounded-[4px] border bg-raised/50 p-2",
            stale && "opacity-60"
          )}
        >
          <Beachball
            mt={cmt.mt}
            plane1={cmt.plane1}
            plane2={cmt.plane2}
            size={72}
            className="shrink-0"
            label={fill(t("eventpanel.beachball_label"), {
              strike: String(Math.round(cmt.plane1.strike)),
              dip: String(Math.round(cmt.plane1.dip)),
              rake: String(Math.round(cmt.plane1.rake)),
            })}
          />
          <div className="min-w-0 flex-1 font-mono text-ui-sm leading-tight tabular-nums">
            <div className="flex items-center justify-between gap-1">
              <span className="font-semibold text-foreground">
                Mw* {fixed(cmt.mw, 2)}
              </span>
              <span className="text-micro text-muted-foreground">
                {cmt.depth_km.toFixed(0)} km · {cmt.shift_s >= 0 ? "+" : ""}
                {cmt.shift_s.toFixed(1)} s
              </span>
            </div>
            <div className="mt-0.5 text-micro text-muted-foreground">
              VR {cmt.vr !== null ? `${Math.round(cmt.vr * 100)}%` : "—"} · DC{" "}
              {Math.round(cmt.dc * 100)}%
            </div>
            <NodalPlanes cmt={cmt} />
            <PtAxesLine mt={cmt.mt} t={t} />
            <div className="mt-0.5 text-micro text-muted-foreground">
              {cmt.n_sta} {t("event.col_stations")} · {cmt.n_comp}{" "}
              {t("event.cmt_components")} · {cmt.band_lo}–{cmt.band_hi} Hz
            </div>
          </div>
        </div>
      ) : null}
      {wphase ? <WphaseSolution wphase={wphase} stale={stale} t={t} /> : null}
      {!cmt && !wphase ? (
        <div
          data-cmt-empty
          className="flex items-center gap-2.5 rounded-[4px] border border-dashed border-border/70 bg-raised/25 px-2.5 py-2"
        >
          <svg
            width={38}
            height={38}
            viewBox="0 0 38 38"
            aria-hidden="true"
            className="shrink-0 text-muted-foreground/45"
          >
            <circle
              cx="19"
              cy="19"
              r="16"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.25"
              strokeDasharray="3 2.5"
            />
            <path
              d="M7 10 Q19 19 31 28 M7 28 Q19 19 31 10"
              fill="none"
              stroke="currentColor"
              strokeWidth="1"
              opacity="0.6"
            />
          </svg>
          <div className="min-w-0 flex-1">
            <div className="text-ui-sm font-medium text-muted-foreground">
              {t("event.focal_mechanism_unavailable")}
            </div>
            <p className="mt-0.5 text-micro leading-snug text-muted-foreground/85">
              {cmtUnavailableReason(event, t)}
            </p>
          </div>
        </div>
      ) : null}
    </section>
  )
}

/** A solution's two nodal planes, strike / dip / rake. */
function NodalPlanes({ cmt }: { cmt: CmtView }) {
  return (
    <>
      <div className="mt-1 text-micro text-foreground/90">
        NP1 {Math.round(cmt.plane1.strike)}° / {Math.round(cmt.plane1.dip)}° /{" "}
        {Math.round(cmt.plane1.rake)}°
      </div>
      <div className="text-micro text-foreground/90">
        NP2 {Math.round(cmt.plane2.strike)}° / {Math.round(cmt.plane2.dip)}° /{" "}
        {Math.round(cmt.plane2.rake)}°
      </div>
    </>
  )
}

/**
 * The W-phase solution, labelled W 相位: beachball, Mww, centroid depth
 * (the depth the search chose) and centroid delay, misfit and
 * double-couple share, nodal planes, the stations used and the W passband
 * (mHz).
 */
function WphaseSolution({
  wphase,
  stale,
  t,
}: {
  wphase: WphaseView
  stale: boolean
  t: Translate
}) {
  const mhz = (hz: number) => String(Math.round(hz * 10_000) / 10)
  return (
    <div
      data-wphase-card
      className={cn(
        "flex items-center gap-2.5 rounded-[4px] border bg-raised/50 p-2",
        stale && "opacity-60"
      )}
    >
      <Beachball
        mt={wphase.mt}
        plane1={wphase.plane1}
        plane2={wphase.plane2}
        size={72}
        className="shrink-0"
        label={fill(t("eventpanel.beachball_label"), {
          strike: String(Math.round(wphase.plane1.strike)),
          dip: String(Math.round(wphase.plane1.dip)),
          rake: String(Math.round(wphase.plane1.rake)),
        })}
      />
      <div className="min-w-0 flex-1 font-mono text-ui-sm leading-tight tabular-nums">
        <div className="flex items-center justify-between gap-1">
          <span className="font-semibold text-foreground">
            {MWW} {fixed(wphase.mw, 2)}
          </span>
          <span
            data-wphase-label
            className="rounded-[2px] border px-1 font-sans text-micro text-muted-foreground"
          >
            {t("event.wphase_label")}
          </span>
        </div>
        <div className="mt-0.5 text-micro text-muted-foreground">
          {fill(t("event.wphase_centroid_depth"), {
            depth: wphase.depth_km.toFixed(0),
          })}{" "}
          · {wphase.shift_s >= 0 ? "+" : ""}
          {wphase.shift_s.toFixed(1)} s
        </div>
        <div
          data-wphase-misfit
          className="mt-0.5 text-micro text-muted-foreground"
        >
          {t("event.wphase_misfit")} {fixed(wphase.misfit, 2)} · DC{" "}
          {Math.round(wphase.dc * 100)}%
        </div>
        <NodalPlanes cmt={wphase} />
        <div className="mt-0.5 text-micro text-muted-foreground">
          {wphase.n_sta} {t("event.col_stations")} · {mhz(wphase.band_lo)}–
          {mhz(wphase.band_hi)} mHz
        </div>
      </div>
    </div>
  )
}

/** The P and T axes as trend / plunge, beside the nodal planes. */
function PtAxesLine({ mt, t }: { mt: readonly number[]; t: Translate }) {
  const axes = principalAxes(mt)
  if (!axes) {
    return null
  }
  const text = (axis: { trend: number; plunge: number }) =>
    `${Math.round(axis.trend)}° / ${Math.round(axis.plunge)}°`
  return (
    <div
      data-cmt-axes
      title={t("event.cmt_axes_tip")}
      className="text-micro text-foreground/90"
    >
      P {text(axes.p)} · T {text(axes.t)}
    </div>
  )
}

/** A trace's plot, in its own units: the SVG stretches to the cell, strokes do not. */
const TRACE_W = 100
/** The trace's height, CSS px (docs/CHARTS.md: tall enough to read). */
const TRACE_H = 44

/** A legend line key, 14 × 2 px (docs/CHARTS.md section 2.5). */
function LineKey({ color, dashed }: { color: string; dashed?: boolean }) {
  return (
    <svg aria-hidden="true" width={14} height={2} className="shrink-0">
      <line
        x1={0}
        x2={14}
        y1={1}
        y2={1}
        stroke={color}
        strokeWidth={2}
        strokeDasharray={dashed ? "4 2" : undefined}
      />
    </svg>
  )
}

/**
 * The time scale bar under a trace column: `seconds` long on a trace that
 * spans `windowS`, as a share of the column's width, with its length.
 */
function TimeScaleBar({
  seconds,
  windowS,
}: {
  seconds: number
  windowS: number
}) {
  const share = Math.min(100, (seconds / windowS) * 100)
  return (
    <div
      data-cmt-fit-scale={seconds}
      className="flex items-center gap-1 font-mono text-micro leading-none text-muted-foreground tabular-nums"
    >
      <span
        aria-hidden="true"
        className="h-1.5 shrink-0 border-x border-b border-foreground"
        style={{ width: `${share}%` }}
      />
      <span className="whitespace-nowrap">{seconds} s</span>
    </div>
  )
}

function FitStationRow({
  fit,
  t,
  ownScale,
}: {
  fit: CmtFitView
  t: Translate
  /** The fits' windows differ: this row draws its own scale bar. */
  ownScale: boolean
}) {
  const shortSta = fit.station.includes(".")
    ? fit.station.split(".").slice(1).join(".")
    : fit.station
  const peak = fitPeak(fit)
  const bar = ownScale ? scaleBarSeconds(fit.window_len_s) : null
  const distance = distanceText(fit.dist_km)
  const azimuth = String(Math.round(fit.az_deg))
  const shift = shiftText(fit.shift_s)

  return (
    <div
      data-cmt-fit-station={fit.station}
      className="flex flex-col gap-1 border-b border-border/30 py-1.5 last:border-b-0 last:pb-0"
    >
      <div
        title={fill(t("event.waveform_fit_row_tip"), {
          station: fit.station,
          dist: distance,
          az: azimuth,
          shift,
        })}
        className="flex items-baseline justify-between gap-1 font-mono text-micro tabular-nums"
      >
        <span className="font-semibold text-foreground">{shortSta}</span>
        <span className="truncate text-muted-foreground">
          {distance} km · {azimuth}° · Δt {shift} s
        </span>
      </div>
      <div className="grid grid-cols-3 gap-1">
        {CMT_COMP_LABELS.map((label, idx) => {
          const obs = fit.obs[idx]
          const syn = fit.syn[idx]
          const cc = fit.cc[idx] ?? null
          const level = ccLevel(cc)
          const hasPair =
            obs !== null &&
            syn !== null &&
            obs !== undefined &&
            syn !== undefined &&
            obs.length >= 2 &&
            syn.length >= 2 &&
            peak > 0
          return (
            <div
              key={label}
              data-cmt-fit-component={label}
              className="flex min-w-0 flex-col gap-0.5 rounded-[3px] border border-border/40 bg-background/50 px-1 py-0.5"
            >
              <div
                title={t("event.waveform_fit_cc_tip")}
                className="flex items-center justify-between gap-1 font-mono text-micro leading-none tabular-nums"
              >
                <span className="font-semibold text-foreground">{label}</span>
                <span
                  data-cmt-fit-cc={cc === null ? "" : cc.toFixed(2)}
                  className="inline-flex items-center gap-0.5 text-foreground"
                >
                  <StatusIcon level={level} className="size-2.5" />
                  CC {ccText(cc)}
                </span>
              </div>
              {hasPair ? (
                <svg
                  viewBox={`0 0 ${TRACE_W} ${TRACE_H}`}
                  preserveAspectRatio="none"
                  className="w-full overflow-visible"
                  style={{ height: TRACE_H }}
                >
                  <line
                    x1="0"
                    y1={TRACE_H / 2}
                    x2={TRACE_W}
                    y2={TRACE_H / 2}
                    stroke="var(--chart-axis)"
                    strokeWidth={1}
                    vectorEffect="non-scaling-stroke"
                  />
                  <polyline
                    data-cmt-fit-trace="obs"
                    fill="none"
                    stroke="var(--foreground)"
                    strokeWidth={1.5}
                    strokeLinejoin="round"
                    vectorEffect="non-scaling-stroke"
                    points={fitPolyline(obs, peak, TRACE_W, TRACE_H)}
                  />
                  <polyline
                    data-cmt-fit-trace="syn"
                    fill="none"
                    stroke="var(--chart-model)"
                    strokeWidth={1.5}
                    strokeDasharray="4 2"
                    strokeLinejoin="round"
                    vectorEffect="non-scaling-stroke"
                    points={fitPolyline(syn, peak, TRACE_W, TRACE_H)}
                  />
                </svg>
              ) : (
                <div
                  className="flex items-center justify-center font-mono text-micro text-muted-foreground/50"
                  style={{ height: TRACE_H }}
                >
                  —
                </div>
              )}
            </div>
          )
        })}
      </div>
      {bar !== null ? (
        <div className="grid grid-cols-3 gap-1">
          <div className="border border-transparent px-1">
            <TimeScaleBar seconds={bar} windowS={fit.window_len_s} />
          </div>
        </div>
      ) : null}
    </div>
  )
}

/**
 * Always-visible Waveform Fitting (CMT observed vs synthetic traces) card.
 * When no waveform fit is available, explicitly displays the reason.
 */
export function WaveformFitCard({
  event,
  t,
}: {
  event: EventView
  t: Translate
}) {
  const stale = staleBanners(event).magnitudes
  const cmt = event.cmt ?? null
  const fits = cmt?.fits ?? []
  const windowS = sharedWindowS(fits)
  const bar = windowS === null ? null : scaleBarSeconds(windowS)

  return (
    <section
      data-waveform-fit-card
      className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5"
    >
      <div className="flex flex-col gap-1">
        <SectionLabel as="h3">{t("event.waveform_fit_title")}</SectionLabel>
        {cmt && fits.length > 0 ? (
          <>
            <p
              data-cmt-fit-meta
              className="text-micro leading-snug text-muted-foreground"
            >
              {fill(t("event.waveform_fit_meta"), {
                lo: String(cmt.band_lo),
                hi: String(cmt.band_hi),
              })}
            </p>
            <div
              data-cmt-fit-legend
              className="flex items-center gap-3 text-micro text-foreground"
            >
              <span className="inline-flex items-center gap-1">
                <LineKey color="var(--foreground)" />
                {t("event.waveform_fit_obs")}
              </span>
              <span className="inline-flex items-center gap-1">
                <LineKey color="var(--chart-model)" dashed />
                {t("event.waveform_fit_syn")}
              </span>
            </div>
          </>
        ) : null}
      </div>
      {cmt && fits.length > 0 ? (
        <div
          data-cmt-fits
          className={cn("flex flex-col", stale && "opacity-60")}
        >
          {fits.map((fit) => (
            <FitStationRow
              key={`${fit.station}.${fit.loc}`}
              fit={fit}
              t={t}
              ownScale={windowS === null}
            />
          ))}
          {bar !== null && windowS !== null ? (
            <div className="grid grid-cols-3 gap-1 pt-1.5">
              <div className="border border-transparent px-1">
                <TimeScaleBar seconds={bar} windowS={windowS} />
              </div>
            </div>
          ) : null}
        </div>
      ) : (
        <div
          data-waveform-fit-empty
          className="rounded-[4px] border border-dashed border-border/70 bg-raised/25 px-2.5 py-2"
        >
          <div className="text-ui-sm font-medium text-muted-foreground">
            {t("event.waveform_fit_unavailable")}
          </div>
          <p className="mt-0.5 text-micro leading-snug text-muted-foreground/85">
            {cmt
              ? t("event.waveform_fit_not_saved")
              : cmtUnavailableReason(event, t)}
          </p>
        </div>
      )}
    </section>
  )
}
