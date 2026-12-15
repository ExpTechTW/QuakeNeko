import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react"
import {
  AlertTriangleIcon,
  CheckCircle2Icon,
  CopyIcon,
  InfoIcon,
  RefreshCwIcon,
  XIcon,
} from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { ChannelDetailsReport } from "@/engine/client.ts"
import { clockMs, fixed, localStamp } from "@/event/format.ts"
import { formatPickMethod } from "@/event/panel.ts"
import { fill } from "@/i18n/index.ts"
import {
  useAppMode,
  useEngine,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import { cn } from "cn"
import {
  CHANNEL_STATUS_META,
  CHANNEL_STATUS_ORDER,
  evaluateChannelStatus,
  type ChannelHealthStatus,
  type ChannelStatusEvaluation,
} from "./rows.ts"

function fmtSci(v: number | null | undefined): string {
  if (v === null || v === undefined || !Number.isFinite(v)) {
    return "—"
  }
  const abs = Math.abs(v)
  if (abs === 0) {
    return "0"
  }
  if (abs >= 1e5 || abs < 1e-2) {
    return v.toExponential(4)
  }
  return v.toLocaleString(undefined, { maximumFractionDigits: 3 })
}

function fmtDuration(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds <= 0) {
    return "0 s"
  }
  if (seconds < 120) {
    return `${seconds.toFixed(1)} s`
  }
  const mins = Math.floor(seconds / 60)
  const rem = seconds - mins * 60
  if (mins < 60) {
    return `${mins}m ${rem.toFixed(0)}s`
  }
  const hrs = Math.floor(mins / 60)
  const remM = mins % 60
  return `${hrs}h ${remM}m`
}

function fmtEpoch(epoch: number | null, offsetSeconds: number): string {
  if (epoch === null || !Number.isFinite(epoch)) {
    return "—"
  }
  return localStamp(epoch, offsetSeconds)
}

function formatPlainSummary(
  r: ChannelDetailsReport,
  statusEval: ChannelStatusEvaluation | null,
  offsetSeconds: number,
  t: (key: string) => string
): string {
  const lines: string[] = [
    `=== ${r.nslc} ===`,
    ...(statusEval
      ? [
          `${t("cd.sec_status")}: ${t(`wave.status_${statusEval.primary}`)}${statusEval.issues.length > 1 ? ` [${statusEval.issues.map((s) => t(`wave.status_${s}`)).join(", ")}]` : ""}`,
        ]
      : []),
    `${t("cd.station")}: ${r.net}.${r.sta}${r.station_name ? ` (${r.station_name})` : ""}`,
    `${t("cd.coords")}: ${r.lat !== null && r.lon !== null ? `${r.lat.toFixed(4)}°, ${r.lon.toFixed(4)}°` : "—"} | ${t("cd.elev")}: ${r.elev_m !== null ? `${r.elev_m.toFixed(1)} m` : "—"}`,
    `${t("cd.sample_rate")}: ${r.sample_rate !== null ? `${r.sample_rate} Hz` : "—"} | ${t("cd.orientation")}: Az ${fixed(r.azimuth, 1)}° / Dip ${fixed(r.dip, 1)}°`,
    `${t("cd.source")}: [${r.source.mode}] ${r.source.name}${r.source.endpoint ? ` (${r.source.endpoint})` : ""}`,
    `${t("cd.buffer_span")}: ${fmtEpoch(r.buffer.start, offsetSeconds)} ~ ${fmtEpoch(r.buffer.end, offsetSeconds)} (${fmtDuration(r.buffer.duration_s)}, ${r.buffer.samples} samples, ${r.buffer.gaps} gaps)`,
    `${t("cd.qc_status")}: ${r.qc_status}${r.station_qc_issue ? ` (station: ${r.station_qc_issue})` : ""}`,
  ]
  if (r.qc) {
    lines.push(
      `QC: range=${fmtSci(r.qc.peak_to_peak)} rms=${fmtSci(r.qc.rms)} mean=${fmtSci(r.qc.mean)} same=${r.qc.same_consecutive_pct.toFixed(1)}% clip=${r.qc.clipped_pct.toFixed(1)}% localAC=${fmtSci(r.qc.local_ac_2s)} driftIQR=${fixed(r.qc.drift_iqr_ratio, 2)}x drift95=${fixed(r.qc.drift_p95_ratio, 2)}x drift10s=${fixed(r.qc.drift_10s_ratio, 2)}x`
    )
  }
  lines.push(
    `${t("cd.response")}: ${r.response.status}${r.response.format ? ` (${r.response.format}${r.response.source_file ? ` · ${r.response.source_file}` : ""})` : ""} sens=${fmtSci(r.response.sensitivity)} ${r.response.input_units} stages=${r.response.stage_count} PAZ=${r.response.has_paz ? `${r.response.zeros_count}Z/${r.response.poles_count}P` : "none"}`
  )
  if (r.event.has_origin) {
    lines.push(
      `${t("cd.event")}: dist=${fixed(r.event.dist_km, 1)} km az=${fixed(r.event.azimuth_deg, 1)}° locate=${r.event.used_in_locate} mags=[${r.event.used_in_magnitudes.join(", ")}]`
    )
  }
  return lines.join("\n")
}

/**
 * Memoised: the wave stage renders up to 10 times a second while live. The
 * Escape listener reads `onClose` through a ref, so it is bound once.
 */
export const ChannelDetailsModal = memo(function ChannelDetailsModal({
  nslc,
  t0,
  t1,
  onClose,
}: {
  nslc: string
  t0?: number
  t1?: number
  onClose: () => void
}) {
  const onCloseRef = useRef(onClose)
  onCloseRef.current = onClose
  const { t } = useLocale()
  const mode = useAppMode()
  const engine = useEngine()
  const stations = useSessionSelector((state) => state.stations)
  const liveChannels = useSessionSelector((state) => state.liveChannels)
  const { offsetSeconds, zone } = useTimeZone()
  const [report, setReport] = useState<ChannelDetailsReport | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)

  const station = useMemo(() => {
    const [net = "", sta = ""] = nslc.split(".")
    return stations.find((s) => s.id.net === net && s.id.sta === sta)
  }, [nslc, stations])

  const load = useCallback(async () => {
    setLoading(true)
    setError(null)
    try {
      const next = await engine.inspectChannel(nslc, { t0, t1 })
      setReport(next)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setLoading(false)
    }
  }, [engine, nslc, t0, t1])

  useEffect(() => {
    void load()
  }, [load])

  useEffect(() => {
    function onKey(ev: KeyboardEvent) {
      if (ev.key === "Escape") {
        ev.preventDefault()
        onCloseRef.current()
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [])

  const qc = report?.qc ?? null
  const qcBad =
    report !== null &&
    report.qc_status !== "pass" &&
    report.qc_status !== "no_data"
  const stationQcBad = report?.station_qc_issue != null
  const respMatched =
    report?.response.status === "matched_db" ||
    report?.response.status === "matched_metadata"
  const isLowGainCha = useMemo(() => {
    const cha = (nslc.split(".")[3] ?? "").trim().toUpperCase()
    const inst = cha[1] ?? ""
    return inst === "N" || inst === "L" || inst === "G"
  }, [nslc])

  const statusEval = useMemo<ChannelStatusEvaluation | null>(() => {
    if (!report) {
      return null
    }
    const effectiveQcReason =
      report.qc_status !== "pass" && report.qc_status !== "no_data"
        ? report.qc_status
        : report.station_qc_issue
    const siblings = report.sibling_channels.map((ch) =>
      ch.split(".").slice(2).join(".")
    )
    return evaluateChannelStatus({
      mode: report.source.mode === "live" ? "live" : mode,
      station,
      nslc: report.nslc,
      liveChannels,
      qcReason: effectiveQcReason,
      rate: report.sample_rate ?? 0,
      noData: report.buffer.samples === 0,
      hasGaps: report.buffer.gaps > 0,
      latencyS: report.source.latency_s,
      hasLocationOverride: report.lat !== null && report.lon !== null,
      responseStatus: report.response.status,
      siblingChannels: siblings,
    })
  }, [liveChannels, mode, report, station])

  async function handleCopy() {
    if (!report) {
      return
    }
    try {
      await navigator.clipboard.writeText(
        formatPlainSummary(report, statusEval, offsetSeconds, t)
      )
      setCopied(true)
      window.setTimeout(() => setCopied(false), 1800)
    } catch {
      // Clipboard may be blocked in headless contexts.
    }
  }

  function issueDetailText(st: ChannelHealthStatus): string {
    if (!statusEval || !report) {
      return t(`wave.status_desc_${st}`)
    }
    if (st === "anomaly" && statusEval.qcReason) {
      return `${t(`qc.reason_${statusEval.qcReason}`)} — ${t("wave.status_desc_anomaly")}`
    }
    if (st === "incomplete_data") {
      return report.buffer.gaps > 0
        ? fill(t("cd.status_detail_gaps"), { n: String(report.buffer.gaps) })
        : t("wave.status_desc_incomplete_data")
    }
    if (st === "missing_response" && statusEval.responseOutOfRange) {
      return t("cd.status_detail_resp_out_of_range")
    }
    if (st === "low_sample_rate" && statusEval.lowSampleRateHz !== null) {
      return fill(t("cd.status_detail_low_rate"), {
        hz: String(statusEval.lowSampleRateHz),
      })
    }
    return t(`wave.status_desc_${st}`)
  }

  return (
    <div
      data-channel-details-modal
      role="dialog"
      aria-modal="true"
      aria-label={t("cd.title")}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-[1px]"
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget) {
          onClose()
        }
      }}
    >
      <div className="flex max-h-[86vh] w-full max-w-2xl flex-col overflow-hidden rounded-[6px] border bg-panel text-foreground shadow-[0_20px_50px_rgb(0_0_0/0.5)]">
        {/* Header */}
        <div className="flex shrink-0 items-center justify-between gap-2 border-b bg-raised/60 px-3 py-2">
          <div className="flex min-w-0 items-center gap-2">
            <InfoIcon className="size-4 shrink-0 text-accent" />
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <span className="truncate font-mono text-[13px] font-semibold">
                  {nslc}
                </span>
                {report?.station_name &&
                report.station_name !== report.sta ? (
                  <span className="truncate text-[11px] text-muted-foreground">
                    {report.station_name}
                  </span>
                ) : null}
              </div>
              <div className="text-[10px] text-muted-foreground">
                {t("cd.title")} · {zone}
              </div>
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {report ? (
              <Button
                type="button"
                size="xs"
                variant="ghost"
                className="gap-1"
                onClick={() => void handleCopy()}
              >
                <CopyIcon className="size-3" />
                <span>
                  {copied ? t("inspector.copied") : t("cd.copy_all")}
                </span>
              </Button>
            ) : null}
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              disabled={loading}
              aria-label={t("cd.refresh")}
              title={t("cd.refresh")}
              onClick={() => void load()}
            >
              <RefreshCwIcon
                className={cn("size-3.5", loading && "animate-spin")}
              />
            </Button>
            <Button
              type="button"
              size="icon-xs"
              variant="ghost"
              aria-label={t("confirm.cancel")}
              onClick={onClose}
            >
              <XIcon className="size-3.5" />
            </Button>
          </div>
        </div>

        {/* Body */}
        <div
          data-scroll
          className="flex min-h-0 flex-1 flex-col gap-2.5 overflow-y-auto p-3 text-[11px]"
        >
          {loading && !report ? (
            <div className="flex items-center justify-center gap-2 py-10 text-muted-foreground">
              <Spinner className="size-4" />
              <span>{t("cd.loading")}</span>
            </div>
          ) : error ? (
            <div className="rounded-[4px] border border-danger/40 bg-danger/10 p-3 text-danger">
              {error}
            </div>
          ) : report ? (
            <>
              {/* 0. Unified Channel Status Summary & Color Legend */}
              {statusEval ? (
                <Section
                  title={t("cd.sec_status")}
                  badge={
                    <span
                      className={cn(
                        "inline-flex items-center gap-1.5 rounded-[3px] border px-1.5 py-0.5 text-[10px] font-medium",
                        CHANNEL_STATUS_META[statusEval.primary].badgeClass
                      )}
                    >
                      <span
                        className={cn(
                          "size-2 shrink-0 rounded-full",
                          CHANNEL_STATUS_META[statusEval.primary].dotClass
                        )}
                      />
                      {t(`wave.status_${statusEval.primary}`)}
                    </span>
                  }
                >
                  {statusEval.issues.length === 0 ? (
                    <div className="flex items-center gap-2 text-[11px] text-[#4ade80]">
                      <CheckCircle2Icon className="size-3.5 shrink-0" />
                      <span>{t("wave.status_desc_ready")}</span>
                    </div>
                  ) : (
                    <div className="flex flex-col gap-1.5">
                      {statusEval.issues.map((st) => (
                        <div
                          key={st}
                          className="flex items-start gap-2 rounded-[3px] border border-border/40 bg-panel/50 px-2 py-1"
                        >
                          <span
                            className={cn(
                              "mt-0.5 inline-flex shrink-0 items-center gap-1 rounded-[2px] border px-1.5 py-px text-[10px] font-medium",
                              CHANNEL_STATUS_META[st].badgeClass
                            )}
                          >
                            <span
                              className={cn(
                                "size-1.5 rounded-full",
                                CHANNEL_STATUS_META[st].dotClass
                              )}
                            />
                            {t(`wave.status_${st}`)}
                          </span>
                          <span className="text-[10px] leading-relaxed text-muted-foreground">
                            {issueDetailText(st)}
                          </span>
                        </div>
                      ))}
                    </div>
                  )}

                  {/* Color Legend (all 8 unified statuses in priority order) */}
                  <div className="mt-2 border-t border-border/40 pt-2">
                    <div className="mb-1.5 flex items-center justify-between text-[10px] text-muted-foreground">
                      <span>{t("cd.color_legend_title")}</span>
                      <span>{t("cd.color_legend_priority")}</span>
                    </div>
                    <div className="grid grid-cols-1 gap-1 sm:grid-cols-2">
                      {CHANNEL_STATUS_ORDER.map((st, idx) => {
                        const active =
                          st === "ready"
                            ? statusEval.primary === "ready"
                            : statusEval.issues.includes(st)
                        return (
                          <div
                            key={st}
                            className={cn(
                              "flex items-start gap-2 rounded-[3px] px-1.5 py-1 text-[10px]",
                              active
                                ? "bg-raised/90 ring-1 ring-border"
                                : "bg-panel/30 opacity-80"
                            )}
                          >
                            <span
                              className={cn(
                                "mt-0.5 h-3.5 w-[3px] shrink-0 rounded-full",
                                CHANNEL_STATUS_META[st].barClass
                              )}
                            />
                            <div className="min-w-0 leading-tight">
                              <div className="flex items-center gap-1 font-medium text-foreground">
                                <span className="font-mono text-[9px] text-muted-foreground">
                                  {idx + 1}.
                                </span>
                                <span>{t(`wave.status_${st}`)}</span>
                              </div>
                              <div className="mt-0.5 text-[9.5px] text-muted-foreground">
                                {t(`wave.status_desc_${st}`)}
                              </div>
                            </div>
                          </div>
                        )
                      })}
                    </div>
                  </div>
                </Section>
              ) : null}

              {/* 1. Station & Channel Identity */}
              <Section title={t("cd.sec_identity")}>
                <Grid>
                  <Item label="NSLC" value={report.nslc} mono />
                  <Item
                    label={t("cd.station")}
                    value={
                      report.station_name && report.station_name !== report.sta
                        ? `${report.net}.${report.sta} · ${report.station_name}`
                        : `${report.net}.${report.sta}`
                    }
                    mono
                  />
                  <Item
                    label={t("cd.coords")}
                    value={
                      report.lat !== null && report.lon !== null
                        ? `${report.lat.toFixed(5)}°, ${report.lon.toFixed(5)}°`
                        : t("cd.unknown")
                    }
                    mono
                    warn={report.lat === null || report.lon === null}
                  />
                  <Item
                    label={t("cd.elev")}
                    value={
                      report.elev_m !== null
                        ? `${report.elev_m.toFixed(1)} m`
                        : "—"
                    }
                    mono
                  />
                  <Item
                    label={t("cd.sample_rate")}
                    value={
                      report.sample_rate !== null
                        ? `${report.sample_rate} Hz`
                        : "—"
                    }
                    mono
                  />
                  <Item
                    label={t("cd.orientation")}
                    value={
                      report.azimuth !== null || report.dip !== null
                        ? `Az ${fixed(report.azimuth, 1)}° / Dip ${fixed(report.dip, 1)}°`
                        : "—"
                    }
                    mono
                  />
                </Grid>
                {report.sibling_channels.length > 0 ? (
                  <div className="mt-1.5 flex flex-wrap items-center gap-1 border-t border-border/40 pt-1.5">
                    <span className="mr-1 text-[10px] text-muted-foreground">
                      {t("cd.siblings")} ({report.sibling_channels.length}):
                    </span>
                    {report.sibling_channels.map((ch) => {
                      const short = ch.split(".").slice(2).join(".")
                      const isSelf = ch === report.nslc
                      return (
                        <span
                          key={ch}
                          className={cn(
                            "rounded-[2px] border px-1 py-px font-mono text-[10px]",
                            isSelf
                              ? "border-accent/60 bg-accent/15 text-accent"
                              : "border-border/60 bg-raised/50 text-muted-foreground"
                          )}
                        >
                          {short}
                        </span>
                      )
                    })}
                  </div>
                ) : null}
              </Section>

              {/* 2. Data Source & Buffer */}
              <Section title={t("cd.sec_source")}>
                <Grid>
                  <Item
                    label={t("cd.mode")}
                    value={t(`cd.mode_${report.source.mode}`)}
                  />
                  <Item
                    label={t("cd.source_name")}
                    value={report.source.name || "—"}
                    mono={report.source.mode === "file"}
                  />
                  <Item
                    label={t("cd.protocol")}
                    value={report.source.protocol.toUpperCase()}
                    mono
                  />
                  {report.source.endpoint ? (
                    <Item
                      label={t("cd.endpoint")}
                      value={report.source.endpoint}
                      mono
                    />
                  ) : null}
                  {report.source.latency_s !== null ? (
                    <Item
                      label={t("cd.latency")}
                      value={`${report.source.latency_s.toFixed(1)} s`}
                      mono
                    />
                  ) : null}
                  <Item
                    label={t("cd.buffer_span")}
                    value={
                      report.buffer.start !== null && report.buffer.end !== null
                        ? `${fmtEpoch(report.buffer.start, offsetSeconds)} ~ ${fmtEpoch(report.buffer.end, offsetSeconds)}`
                        : t("cd.no_data")
                    }
                    mono
                    span2
                  />
                  <Item
                    label={t("cd.duration")}
                    value={fmtDuration(report.buffer.duration_s)}
                    mono
                  />
                  <Item
                    label={t("cd.samples_gaps")}
                    value={fill(t("cd.samples_gaps_fmt"), {
                      samples: report.buffer.samples.toLocaleString(),
                      segments: String(report.buffer.segments),
                      gaps: String(report.buffer.gaps),
                    })}
                    mono
                    warn={report.buffer.gaps > 0}
                  />
                </Grid>
              </Section>

              {/* 3. Waveform QC */}
              <Section
                title={t("cd.sec_qc")}
                badge={
                  qcBad ? (
                    <Badge tone="danger">
                      <AlertTriangleIcon className="size-3" />
                      {t(`qc.reason_${report.qc_status}`)}
                    </Badge>
                  ) : stationQcBad ? (
                    <Badge tone="warn">
                      <AlertTriangleIcon className="size-3" />
                      {t("cd.qc_station_excluded")}
                    </Badge>
                  ) : report.qc_status === "pass" ? (
                    <Badge tone="ok">
                      <CheckCircle2Icon className="size-3" />
                      {t("cd.qc_pass")}
                    </Badge>
                  ) : (
                    <Badge tone="muted">{t("cd.no_data")}</Badge>
                  )
                }
              >
                {stationQcBad && !qcBad ? (
                  <p className="mb-1.5 rounded-[3px] border border-danger/40 bg-danger/10 px-2 py-1 text-[10px] text-danger">
                    {fill(t("cd.station_qc_banner"), {
                      reason: t(`qc.reason_${report.station_qc_issue}`),
                    })}
                  </p>
                ) : null}
                {qc ? (
                  <Grid cols={3}>
                    <Item
                      label={t("cd.qc_window")}
                      value={`${fmtDuration(qc.duration_s)} (${qc.finite_count.toLocaleString()})`}
                      mono
                    />
                    <Item
                      label={t("cd.qc_encoding")}
                      value={
                        qc.all_integer
                          ? t("cd.qc_integer")
                          : t("cd.qc_float")
                      }
                    />
                    <Item
                      label={t("cd.qc_p2p")}
                      value={fmtSci(qc.peak_to_peak)}
                      mono
                      danger={
                        qc.all_integer &&
                        !isLowGainCha &&
                        qc.duration_s >= 30 &&
                        (qc.peak_to_peak ?? 0) <= 20
                      }
                    />
                    <Item
                      label={t("cd.qc_min_max")}
                      value={`${fmtSci(qc.min)} / ${fmtSci(qc.max)}`}
                      mono
                    />
                    <Item
                      label={t("cd.qc_mean")}
                      value={fmtSci(qc.mean)}
                      mono
                    />
                    <Item label="RMS" value={fmtSci(qc.rms)} mono />
                    <Item
                      label={t("cd.qc_same_pct")}
                      value={`${qc.same_consecutive_pct.toFixed(1)}%`}
                      mono
                      danger={qc.same_consecutive_pct >= 98}
                    />
                    <Item
                      label={t("cd.qc_clipped_pct")}
                      value={`${qc.clipped_pct.toFixed(1)}%`}
                      mono
                      danger={qc.clipped_pct > 25}
                    />
                    <Item
                      label={t("cd.qc_local_ac")}
                      value={fmtSci(qc.local_ac_2s)}
                      mono
                      danger={
                        qc.all_integer &&
                        !isLowGainCha &&
                        qc.local_ac_2s !== null &&
                        qc.local_ac_2s <= 12 &&
                        (qc.rms ?? 0) <= 15 &&
                        (qc.peak_to_peak ?? 0) <= 250
                      }
                    />
                    <Item
                      label={t("cd.qc_drift_iqr")}
                      value={
                        qc.baseline_iqr_2s !== null
                          ? `${fmtSci(qc.baseline_iqr_2s)} (${fixed(qc.drift_iqr_ratio, 2)}×)`
                          : "—"
                      }
                      mono
                      danger={(qc.drift_iqr_ratio ?? 0) > 2.2 && qcBad}
                    />
                    <Item
                      label={t("cd.qc_drift_p95")}
                      value={
                        qc.baseline_p95_2s !== null
                          ? `${fmtSci(qc.baseline_p95_2s)} (${fixed(qc.drift_p95_ratio, 2)}×)`
                          : "—"
                      }
                      mono
                      danger={(qc.drift_p95_ratio ?? 0) > 5.5 && qcBad}
                    />
                    <Item
                      label={t("cd.qc_drift_10s")}
                      value={
                        qc.baseline_p95_10s !== null
                          ? `${fmtSci(qc.baseline_p95_10s)} (${fixed(qc.drift_10s_ratio, 2)}×)`
                          : "—"
                      }
                      mono
                      danger={(qc.drift_10s_ratio ?? 0) > 5.0 && qcBad}
                    />
                  </Grid>
                ) : (
                  <p className="text-[10px] text-muted-foreground">
                    {t("cd.qc_no_samples")}
                  </p>
                )}
              </Section>

              {/* 4. Instrument Response */}
              <Section
                title={t("cd.sec_response")}
                badge={
                  respMatched ? (
                    <Badge tone="ok">
                      <CheckCircle2Icon className="size-3" />
                      {t(`cd.resp_${report.response.status}`)}
                    </Badge>
                  ) : (
                    <Badge tone="warn">
                      <AlertTriangleIcon className="size-3" />
                      {t(`cd.resp_${report.response.status}`)}
                    </Badge>
                  )
                }
              >
                {respMatched ? (
                  <Grid>
                    <Item
                      label={t("cd.resp_format")}
                      value={
                        report.response.source_file
                          ? `${report.response.format} · ${report.response.source_file}`
                          : report.response.format || "—"
                      }
                      mono
                      span2
                    />
                    <Item
                      label={t("cd.resp_sensitivity")}
                      value={
                        report.response.sensitivity !== null
                          ? `${fmtSci(report.response.sensitivity)}${report.response.sensitivity_freq ? ` @ ${report.response.sensitivity_freq} Hz` : ""}`
                          : "—"
                      }
                      mono
                    />
                    <Item
                      label={t("cd.resp_units")}
                      value={report.response.input_units || "—"}
                      mono
                    />
                    <Item
                      label={t("cd.resp_epoch")}
                      value={
                        report.response.epoch_start !== null
                          ? `${fmtEpoch(report.response.epoch_start, offsetSeconds)} ~ ${report.response.epoch_end !== null ? fmtEpoch(report.response.epoch_end, offsetSeconds) : t("cd.resp_open_end")}`
                          : "—"
                      }
                      mono
                      span2
                    />
                    <Item
                      label={t("cd.resp_stages")}
                      value={String(report.response.stage_count)}
                      mono
                    />
                    <Item
                      label="PAZ"
                      value={
                        report.response.has_paz
                          ? `${report.response.zeros_count} Z / ${report.response.poles_count} P${report.response.normalization_a0 !== null ? ` · A0=${fmtSci(report.response.normalization_a0)}` : ""}`
                          : t("cd.resp_scalar_only")
                      }
                      mono
                    />
                  </Grid>
                ) : report.response.status === "out_of_range" &&
                  report.response.available_epochs.length > 0 ? (
                  <div className="flex flex-col gap-1">
                    <p className="text-[10px] text-accent">
                      {t("cd.resp_out_of_range_hint")}
                    </p>
                    <div className="flex flex-col gap-0.5 rounded-[3px] border border-border/60 bg-background/50 p-1.5 font-mono text-[10px]">
                      {report.response.available_epochs.map((ep, idx) => (
                        <div
                          key={`${ep.start}-${idx}`}
                          className="flex items-center justify-between gap-2 text-muted-foreground"
                        >
                          <span>
                            {fmtEpoch(ep.start, offsetSeconds)} ~{" "}
                            {ep.end !== null
                              ? fmtEpoch(ep.end, offsetSeconds)
                              : t("cd.resp_open_end")}
                          </span>
                          <span className="truncate text-dim">
                            {ep.format} · {ep.source_file}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                ) : (
                  <p className="text-[10px] text-muted-foreground">
                    {t("cd.resp_missing_hint")}
                  </p>
                )}
              </Section>

              {/* 5. Current Event Participation */}
              <Section title={t("cd.sec_event")}>
                {report.event.has_origin ? (
                  <>
                    <Grid>
                      <Item
                        label={t("cd.ev_dist_az")}
                        value={`${fixed(report.event.dist_km, 1)} km · ${fixed(report.event.azimuth_deg, 1)}°`}
                        mono
                      />
                      <Item
                        label={t("cd.ev_locate")}
                        value={
                          report.event.used_in_locate
                            ? t("cd.ev_used")
                            : t("cd.ev_not_used")
                        }
                      />
                      <Item
                        label={t("cd.ev_magnitudes")}
                        value={
                          report.event.used_in_magnitudes.length > 0
                            ? report.event.used_in_magnitudes.join(", ")
                            : t("cd.ev_none")
                        }
                        mono
                        span2
                      />
                    </Grid>
                    {report.event.picks.length > 0 ? (
                      <div className="mt-1.5 flex flex-col gap-0.5 border-t border-border/40 pt-1.5 font-mono text-[10px] tabular-nums">
                        {report.event.picks.map((p, idx) => (
                          <div
                            key={`${p.phase}-${p.time}-${idx}`}
                            className="flex items-center justify-between gap-2"
                          >
                            <span className="flex items-center gap-1.5">
                              <span
                                className={cn(
                                  "font-semibold",
                                  p.phase === "P"
                                    ? "text-phase-p"
                                    : "text-phase-s"
                                )}
                              >
                                {p.phase}
                              </span>
                              <span>{clockMs(p.time, offsetSeconds)}</span>
                              <span className="text-muted-foreground">
                                ({p.nslc.split(".").at(-1)})
                              </span>
                            </span>
                            <span className="text-muted-foreground">
                              {formatPickMethod(p.method, t)} · W{p.weight}
                              {p.residual !== null
                                ? ` · ${p.residual >= 0 ? "+" : ""}${p.residual.toFixed(2)}s`
                                : ""}
                            </span>
                          </div>
                        ))}
                      </div>
                    ) : null}
                  </>
                ) : (
                  <p className="text-[10px] text-muted-foreground">
                    {t("cd.ev_no_origin")}
                  </p>
                )}
              </Section>
            </>
          ) : null}
        </div>
      </div>
    </div>
  )
})

function Section({
  title,
  badge,
  children,
}: {
  title: string
  badge?: React.ReactNode
  children: React.ReactNode
}) {
  return (
    <section className="rounded-[4px] border border-border/70 bg-raised/30 p-2.5">
      <div className="mb-1.5 flex items-center justify-between gap-2">
        <h4 className="text-[11px] font-medium text-muted-foreground">
          {title}
        </h4>
        {badge}
      </div>
      {children}
    </section>
  )
}

function Grid({
  cols = 2,
  children,
}: {
  cols?: 2 | 3
  children: React.ReactNode
}) {
  return (
    <div
      className={cn(
        "grid gap-x-3 gap-y-1.5",
        cols === 3 ? "grid-cols-2 sm:grid-cols-3" : "grid-cols-1 sm:grid-cols-2"
      )}
    >
      {children}
    </div>
  )
}

function Item({
  label,
  value,
  mono,
  warn,
  danger,
  span2,
}: {
  label: string
  value: string
  mono?: boolean
  warn?: boolean
  danger?: boolean
  span2?: boolean
}) {
  return (
    <div className={cn("min-w-0", span2 && "sm:col-span-2")}>
      <div className="text-[10px] leading-tight text-muted-foreground">
        {label}
      </div>
      <div
        title={value}
        className={cn(
          "truncate text-[11px] leading-snug",
          mono && "font-mono tabular-nums",
          danger
            ? "font-semibold text-danger"
            : warn
              ? "text-accent"
              : "text-foreground"
        )}
      >
        {value}
      </div>
    </div>
  )
}

function Badge({
  tone,
  children,
}: {
  tone: "ok" | "warn" | "danger" | "muted"
  children: React.ReactNode
}) {
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 rounded-[3px] border px-1.5 py-0.5 text-[10px] font-medium",
        tone === "ok" && "border-live/40 bg-live/15 text-live",
        tone === "warn" && "border-accent/40 bg-accent/15 text-accent",
        tone === "danger" && "border-danger/40 bg-danger/15 text-danger",
        tone === "muted" && "border-border bg-raised text-muted-foreground"
      )}
    >
      {children}
    </span>
  )
}
