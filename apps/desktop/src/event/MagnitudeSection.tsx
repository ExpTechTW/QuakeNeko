import type {
  CmtFitView,
  EventView,
  MagnitudeDiagnosticView,
} from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { cn } from "cn"
import { SectionLabel } from "@/components/ui/section-label.tsx"
import { Beachball } from "./Beachball.tsx"
import { StaleBanner } from "./controls.tsx"
import { fixed, preferredMagnitude } from "./format.ts"
import { staleBanners, type Translate } from "./panel.ts"

const CANONICAL_MAG_TYPES = ["ML", "ML*", "Mw", "Mw*", "Mpd", "Md"] as const
const CMT_COMP_LABELS = ["N", "E", "Z"] as const

function diagnosticReason(
  diag: MagnitudeDiagnosticView | undefined,
  t: Translate
): string {
  if (!diag) {
    return t("event.mag_reason_unavailable")
  }
  switch (diag.reason) {
    case "no_origin":
      return t("event.cmt_reason_no_origin")
    case "no_response":
      return t("event.mag_reason_no_response")
    case "missing_horizontal":
      return t("event.mag_reason_missing_horizontal")
    case "missing_broadband_3c":
    case "no_broadband":
      return t("event.mag_reason_missing_broadband_3c")
    case "no_p_picks":
      return t("event.mag_reason_no_p_picks")
    case "insufficient_waveform":
    case "insufficient_window":
      return t("event.mag_reason_insufficient_waveform")
    case "out_of_range":
      return diag.detail
        ? fill(t("event.cmt_reason_out_of_range_detail"), {
            range: diag.detail,
          })
        : t("event.cmt_reason_out_of_range")
    case "clipped":
      return t("event.mag_reason_clipped")
    case "low_snr":
      return diag.detail
        ? fill(t("event.cmt_reason_low_snr_detail"), {
            band: diag.detail,
            n: String(diag.n_valid),
            min: String(diag.min_stations),
          })
        : t("event.mag_reason_low_snr")
    case "no_gf":
      return t("event.mag_reason_no_gf")
    case "quality_failed":
    case "inversion_failed":
      return t("event.mag_reason_quality_failed")
    case "mag_disagreement":
      return diag.detail
        ? fill(t("event.cmt_reason_mag_disagreement_detail"), {
            detail: diag.detail,
          })
        : t("event.cmt_reason_mag_disagreement")
    case "no_waveforms":
      return t("event.mag_reason_no_waveforms")
    case "too_few_stations":
      return fill(t("event.mag_reason_too_few_stations"), {
        n: String(diag.n_valid),
        min: String(diag.min_stations),
      })
    default:
      return t("event.mag_reason_unavailable")
  }
}

function cmtUnavailableReason(event: EventView, t: Translate): string {
  if (!event.origin) {
    return t("event.cmt_reason_no_origin")
  }
  const diag = (event.magnitude_diagnostics ?? []).find(
    (d) => d.mag_type === "Mw*"
  )
  if (diag) {
    return diagnosticReason(diag, t)
  }
  return t("event.cmt_reason_not_run")
}

/**
 * Magnitudes table (ML, ML*, Mw, Mw*, Mpd, Md…) rendered inside the Overview
 * sub-tab once located. Lists every canonical magnitude scale and explains why
 * uncomputed scales were skipped.
 */
export function MagnitudeCard({
  event,
  t,
}: {
  event: EventView
  t: Translate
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

  return (
    <section className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5">
      <SectionLabel as="h3">{t("inspector.step_magnitude")}</SectionLabel>
      {stale ? (
        <StaleBanner data="magnitudes" text={t("event.magnitudes_stale")} />
      ) : null}
      <table
        data-magnitudes
        className={cn(
          "w-full table-fixed border-collapse font-mono text-[11px] tabular-nums",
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
          <tr className="h-5 border-b font-sans text-[10px] text-muted-foreground">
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
              const isPreferred =
                preferred?.mag_type === magnitude.mag_type &&
                preferred.value === magnitude.value
              return (
                <tr
                  key={magType}
                  data-magnitude={magnitude.mag_type}
                  title={magType === "Md" ? t("event.mag_md_note") : undefined}
                  className={cn(
                    "h-6 border-b border-border/30 last:border-b-0",
                    isPreferred && "font-semibold text-foreground"
                  )}
                >
                  <td className="truncate">{magnitude.mag_type}</td>
                  <td className="truncate text-right">
                    {fixed(magnitude.value, 2)}
                  </td>
                  <td className="truncate text-right text-muted-foreground">
                    {fixed(magnitude.uncertainty, 2)}
                  </td>
                  <td className="truncate text-right text-muted-foreground">
                    {magnitude.n_used}
                  </td>
                </tr>
              )
            }
            const reason = diagnosticReason(diagByType.get(magType), t)
            return (
              <tr
                key={magType}
                data-magnitude-missing={magType}
                className="h-6 border-b border-border/30 last:border-b-0"
              >
                <td className="truncate text-muted-foreground/70">{magType}</td>
                <td
                  colSpan={3}
                  title={reason}
                  className="truncate text-right font-sans text-[10px] text-muted-foreground/80"
                >
                  {reason}
                </td>
              </tr>
            )
          })}
          {extras.map((magnitude, index) => {
            const isPreferred =
              preferred?.mag_type === magnitude.mag_type &&
              preferred.value === magnitude.value
            return (
              <tr
                key={`${magnitude.mag_type}-${index}`}
                data-magnitude={magnitude.mag_type}
                className={cn(
                  "h-6 border-b border-border/30 last:border-b-0",
                  isPreferred && "font-semibold text-foreground"
                )}
              >
                <td className="truncate">{magnitude.mag_type}</td>
                <td className="truncate text-right">
                  {fixed(magnitude.value, 2)}
                </td>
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
      {hasMd && missingResponse ? (
        <p className="text-[10px] leading-snug text-muted-foreground">
          {t("event.mag_md_note")}
        </p>
      ) : null}
    </section>
  )
}

/**
 * Always-visible Focal Mechanism (CMT beachball & nodal planes) card.
 * When CMT did not produce a solution, explicitly displays the reason.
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

  return (
    <section
      data-focal-mechanism-card
      className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5"
    >
      <div className="flex items-center justify-between gap-2">
        <SectionLabel as="h3">{t("event.focal_mechanism_title")}</SectionLabel>
        {cmt ? (
          <span className="rounded-[2px] border px-1 font-mono text-[10px] text-muted-foreground">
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
            size={56}
            className="shrink-0"
            label={fill(t("eventpanel.beachball_label"), {
              strike: String(Math.round(cmt.plane1.strike)),
              dip: String(Math.round(cmt.plane1.dip)),
              rake: String(Math.round(cmt.plane1.rake)),
            })}
          />
          <div className="min-w-0 flex-1 font-mono text-[11px] leading-tight tabular-nums">
            <div className="flex items-center justify-between gap-1">
              <span className="font-semibold text-foreground">
                Mw* {fixed(cmt.mw, 2)}
              </span>
              <span className="text-[10px] text-muted-foreground">
                {cmt.depth_km.toFixed(0)} km ·{" "}
                {cmt.shift_s >= 0 ? "+" : ""}
                {cmt.shift_s.toFixed(1)} s
              </span>
            </div>
            <div className="mt-0.5 text-[10px] text-muted-foreground">
              VR{" "}
              {cmt.vr !== null ? `${Math.round(cmt.vr * 100)}%` : "—"} · DC{" "}
              {Math.round(cmt.dc * 100)}%
            </div>
            <div className="mt-1 text-[10px] text-foreground/90">
              NP1 {Math.round(cmt.plane1.strike)}° /{" "}
              {Math.round(cmt.plane1.dip)}° / {Math.round(cmt.plane1.rake)}°
            </div>
            <div className="text-[10px] text-foreground/90">
              NP2 {Math.round(cmt.plane2.strike)}° /{" "}
              {Math.round(cmt.plane2.dip)}° / {Math.round(cmt.plane2.rake)}°
            </div>
            <div className="mt-0.5 text-[10px] text-muted-foreground">
              {cmt.n_sta} {t("event.col_stations")} · {cmt.n_comp}{" "}
              {t("event.cmt_components")} · {cmt.band_lo}–{cmt.band_hi} Hz
            </div>
          </div>
        </div>
      ) : (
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
            <div className="text-[11px] font-medium text-muted-foreground">
              {t("event.focal_mechanism_unavailable")}
            </div>
            <p className="mt-0.5 text-[10px] leading-snug text-muted-foreground/85">
              {cmtUnavailableReason(event, t)}
            </p>
          </div>
        </div>
      )}
    </section>
  )
}

function fitPolyline(samples: number[], peak: number, w: number, h: number): string {
  if (samples.length < 2 || peak <= 0) {
    return ""
  }
  const mid = h / 2
  const scale = (h * 0.42) / peak
  const denom = samples.length - 1
  const pts: string[] = []
  for (let i = 0; i < samples.length; i += 1) {
    const x = (i / denom) * w
    const y = mid - samples[i] * scale
    pts.push(`${x.toFixed(1)},${y.toFixed(1)}`)
  }
  return pts.join(" ")
}

function FitStationRow({ fit }: { fit: CmtFitView }) {
  const shortSta = fit.station.includes(".")
    ? fit.station.split(".").slice(1).join(".")
    : fit.station
  let peak = 0
  for (let c = 0; c < 3; c += 1) {
    for (const arr of [fit.obs[c], fit.syn[c]]) {
      if (!arr) {
        continue
      }
      for (const v of arr) {
        const a = Math.abs(v)
        if (Number.isFinite(a) && a > peak) {
          peak = a
        }
      }
    }
  }
  const w = 78
  const h = 24

  return (
    <div
      data-cmt-fit-station={fit.station}
      className="flex flex-col gap-1 border-b border-border/30 py-1.5 last:border-b-0 last:pb-0"
    >
      <div className="flex items-center justify-between gap-1 font-mono text-[10px] tabular-nums">
        <span className="font-semibold text-foreground">{shortSta}</span>
        <span className="truncate text-muted-foreground">
          {Math.round(fit.dist_km)} km · {Math.round(fit.az_deg)}°
          {Math.abs(fit.shift_s) >= 0.05
            ? ` · ${fit.shift_s >= 0 ? "+" : ""}${fit.shift_s.toFixed(1)}s`
            : ""}
        </span>
      </div>
      <div className="grid grid-cols-3 gap-1">
        {CMT_COMP_LABELS.map((label, idx) => {
          const obs = fit.obs[idx]
          const syn = fit.syn[idx]
          const cc = fit.cc[idx]
          const hasPair =
            obs !== null &&
            syn !== null &&
            obs.length >= 2 &&
            syn.length >= 2 &&
            peak > 0
          return (
            <div
              key={label}
              className="flex flex-col rounded-[3px] border border-border/40 bg-background/50 px-1 py-0.5"
            >
              <div className="flex items-center justify-between font-mono text-[9px] leading-none tabular-nums">
                <span className="text-muted-foreground">{label}</span>
                <span
                  className={cn(
                    cc !== null && cc >= 0.6
                      ? "text-live"
                      : cc !== null && cc >= 0.3
                        ? "text-accent"
                        : "text-muted-foreground/75"
                  )}
                >
                  {cc !== null ? `${Math.round(cc * 100)}%` : "—"}
                </span>
              </div>
              {hasPair ? (
                <svg
                  viewBox={`0 0 ${w} ${h}`}
                  className="mt-0.5 h-6 w-full overflow-visible"
                  preserveAspectRatio="none"
                >
                  <line
                    x1="0"
                    y1={h / 2}
                    x2={w}
                    y2={h / 2}
                    stroke="currentColor"
                    strokeWidth="0.5"
                    className="text-border"
                  />
                  <polyline
                    fill="none"
                    stroke="currentColor"
                    strokeWidth="1.1"
                    className="text-foreground/90"
                    points={fitPolyline(obs, peak, w, h)}
                  />
                  <polyline
                    fill="none"
                    stroke="var(--phase-s)"
                    strokeWidth="1.1"
                    strokeDasharray="2.5 1.5"
                    points={fitPolyline(syn, peak, w, h)}
                  />
                </svg>
              ) : (
                <div className="mt-0.5 flex h-6 items-center justify-center font-mono text-[9px] text-muted-foreground/50">
                  —
                </div>
              )}
            </div>
          )
        })}
      </div>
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

  return (
    <section
      data-waveform-fit-card
      className="flex flex-col gap-2 rounded-[5px] border bg-panel p-2.5"
    >
      <div className="flex items-center justify-between gap-2">
        <SectionLabel as="h3">{t("event.waveform_fit_title")}</SectionLabel>
        {cmt && fits.length > 0 ? (
          <div className="flex items-center gap-2 font-sans text-[10px] text-muted-foreground">
            <span className="inline-flex items-center gap-1">
              <span className="inline-block h-0 w-2.5 border-t-[1.5px] border-foreground/90" />
              {t("event.waveform_fit_obs")}
            </span>
            <span className="inline-flex items-center gap-1">
              <span
                className="inline-block h-0 w-2.5 border-t-[1.5px] border-dashed"
                style={{ borderColor: "var(--phase-s)" }}
              />
              {t("event.waveform_fit_syn")}
            </span>
          </div>
        ) : null}
      </div>
      {cmt && fits.length > 0 ? (
        <div
          data-cmt-fits
          className={cn("flex flex-col", stale && "opacity-60")}
        >
          {fits.map((fit) => (
            <FitStationRow key={`${fit.station}.${fit.loc}`} fit={fit} />
          ))}
        </div>
      ) : (
        <div
          data-waveform-fit-empty
          className="rounded-[4px] border border-dashed border-border/70 bg-raised/25 px-2.5 py-2"
        >
          <div className="text-[11px] font-medium text-muted-foreground">
            {t("event.waveform_fit_unavailable")}
          </div>
          <p className="mt-0.5 text-[10px] leading-snug text-muted-foreground/85">
            {cmt
              ? t("event.waveform_fit_not_saved")
              : cmtUnavailableReason(event, t)}
          </p>
        </div>
      )}
    </section>
  )
}
