import { useCallback, useEffect, useRef, useState } from "react"
import { isTauri } from "@tauri-apps/api/core"
import { getCurrentWebview } from "@tauri-apps/api/webview"
import { getCurrentWindow } from "@tauri-apps/api/window"
import {
  ActivityIcon,
  AlertTriangleIcon,
  CheckCircle2Icon,
  DatabaseIcon,
  ImageIcon,
  UploadIcon,
} from "lucide-react"

import { useResolvedTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button, buttonVariants } from "@/components/ui/button.tsx"
import { Dialog, DialogClose, DialogTitle } from "@/components/ui/dialog.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  CalibrationMode,
  ChannelAnalysisReport,
  EngineClient,
} from "@/engine/client.ts"
import { localClock, localStamp, zoneLabel } from "@/event/format.ts"
import { fill, translate } from "@/i18n/index.ts"
import { formatSignificant } from "@/lib/significant.ts"
import { token } from "@/lib/tokens.ts"
import {
  attachConfigMirror,
  useGeneral,
  useResponsesSummary,
} from "@/state/config.ts"
import { noticeHub } from "@/state/hub.ts"
import { routeAnalysisDrop } from "@/state/responseDrops.ts"
import { cn } from "cn"
import {
  AmplitudeBandCanvas,
  HusidCanvas,
  LogSpectrumCanvas,
  COMPONENT_COLORS,
  LpgmSpectrumCanvas,
  TriaxialWaveformCanvas,
  type TierBand,
} from "./AnalysisCharts.tsx"
import { AnalysisShareModal } from "./AnalysisShareModal.tsx"
import { ResponseImportDialog } from "./ResponseImportModal.tsx"
import { ResponsesSettingsSection } from "./ResponsesSettings.tsx"

/** CWA seismic intensity 0–7: the scale's published colours. */
const INTENSITY_BADGE_STYLE: Record<string, { bg: string; fg: string }> = {
  "0": { bg: "#64748b", fg: "#ffffff" },
  "1": { bg: "#3b82f6", fg: "#ffffff" },
  "2": { bg: "#06b6d4", fg: "#0f172a" },
  "3": { bg: "#22c55e", fg: "#0f172a" },
  "4": { bg: "#eab308", fg: "#0f172a" },
  "5-": { bg: "#f97316", fg: "#ffffff" },
  "5+": { bg: "#ea580c", fg: "#ffffff" },
  "6-": { bg: "#ef4444", fg: "#ffffff" },
  "6+": { bg: "#b91c1c", fg: "#ffffff" },
  "7": { bg: "#9333ea", fg: "#ffffff" },
}

/** JMA long-period ground motion classes 0–4: the scale's published colours. */
const LPGM_BADGE_STYLE: Record<number, { bg: string; fg: string }> = {
  0: { bg: "#64748b", fg: "#ffffff" },
  1: { bg: "#3b82f6", fg: "#ffffff" },
  2: { bg: "#eab308", fg: "#0f172a" },
  3: { bg: "#f97316", fg: "#ffffff" },
  4: { bg: "#dc2626", fg: "#ffffff" },
}

/** Scales without a colour standard (CSIS, MMI): a neutral badge. */
const NEUTRAL_BADGE = { bg: "var(--raised)", fg: "var(--foreground)" }

const CWA_PGA_BANDS: TierBand[] = [
  { lo: 0, hi: 0.8, label: "0", colorIdx: 0 },
  { lo: 0.8, hi: 2.5, label: "1", colorIdx: 1 },
  { lo: 2.5, hi: 8.0, label: "2", colorIdx: 2 },
  { lo: 8.0, hi: 25.0, label: "3", colorIdx: 3 },
  { lo: 25.0, hi: 80.0, label: "4", colorIdx: 4 },
  { lo: 80.0, hi: 1e9, label: "PGV", colorIdx: -1 },
]

const CWA_PGV_BANDS: TierBand[] = [
  { lo: 0, hi: 15, label: "4", colorIdx: 4 },
  { lo: 15, hi: 30, label: "5-", colorIdx: 5 },
  { lo: 30, hi: 50, label: "5+", colorIdx: 6 },
  { lo: 50, hi: 80, label: "6-", colorIdx: 7 },
  { lo: 80, hi: 140, label: "6+", colorIdx: 8 },
  { lo: 140, hi: 1e9, label: "7", colorIdx: 9 },
]

const JMA_RT_BANDS: TierBand[] = [
  { lo: 0, hi: 0.5, label: "0", colorIdx: 0 },
  { lo: 0.5, hi: 1.5, label: "1", colorIdx: 1 },
  { lo: 1.5, hi: 2.5, label: "2", colorIdx: 2 },
  { lo: 2.5, hi: 3.5, label: "3", colorIdx: 3 },
  { lo: 3.5, hi: 4.5, label: "4", colorIdx: 4 },
  { lo: 4.5, hi: 5.0, label: "5-", colorIdx: 5 },
  { lo: 5.0, hi: 5.5, label: "5+", colorIdx: 6 },
  { lo: 5.5, hi: 6.0, label: "6-", colorIdx: 7 },
  { lo: 6.0, hi: 6.5, label: "6+", colorIdx: 8 },
  { lo: 6.5, hi: 7.5, label: "7", colorIdx: 9 },
]

function floor1(v: number): string {
  return (Math.floor(Math.round(v * 100) / 10) / 10).toFixed(1)
}

function fmtNum(v: number, digits = 2): string {
  if (!Number.isFinite(v)) {
    return "—"
  }
  const a = Math.abs(v)
  if (a === 0) {
    return (0).toFixed(digits)
  }
  if (a < 0.001) {
    return v.toExponential(2)
  }
  return v.toFixed(digits)
}

function fmtSci(v: number | null): string {
  if (v === null || !Number.isFinite(v) || v === 0) {
    return "—"
  }
  return Math.abs(v) >= 1e5 || Math.abs(v) < 1e-2
    ? v.toExponential(3)
    : v.toFixed(3)
}

export function AnalysisWindow({
  engine,
  nslc,
  initialT0,
  initialT1,
}: {
  engine: EngineClient
  nslc: string
  initialT0: number | null
  initialT1: number | null
}) {
  // The engine's `general`: a language chosen in any window shows here too (X3).
  const { locale } = useGeneral()
  const t = useCallback((key: string) => translate(locale, key), [locale])
  const { offsetSeconds } = useTimeZone()
  const dark = useResolvedTheme() === "dark"
  const componentColors = COMPONENT_COLORS[dark ? "dark" : "light"]

  const [calibration, setCalibration] = useState<CalibrationMode>("auto")
  const [useViewportSpan, setUseViewportSpan] = useState(
    initialT0 !== null && initialT1 !== null && initialT1 > initialT0
  )
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [report, setReport] = useState<ChannelAnalysisReport | null>(null)
  const [responsesOpen, setResponsesOpen] = useState(false)
  // Response files dropped on the window, waiting for 暫時使用 / 保存.
  const [dropPaths, setDropPaths] = useState<string[] | null>(null)
  const [dragging, setDragging] = useState(false)
  const [dropNone, setDropNone] = useState(false)
  // Read when a drop comes: the 儀器響應 dialog's panel owns drops while it
  // is open (it saves them), and an open question takes no second drop.
  const dropOwned = useRef(false)
  useEffect(() => {
    dropOwned.current = responsesOpen || dropPaths !== null
  }, [responsesOpen, dropPaths])
  const [shareOpen, setShareOpen] = useState(false)
  const [rsMode, setRsMode] = useState<"sv" | "sa">("sv")
  const [engTab, setEngTab] = useState<"lpgm" | "hvsr" | "husid">("lpgm")

  // The window's notices come through the webview's hub, which keeps the
  // settings mirror current: the responses summary is read from it, so an
  // import or delete in any window shows here (docs/STATE.md D18).
  const respSummary = useResponsesSummary(engine)
  useEffect(() => {
    const hub = noticeHub(engine)
    const detach = attachConfigMirror(hub)
    void hub.start().catch(() => undefined)
    return detach
  }, [engine])

  const runAnalysis = useCallback(
    async (modeOverride?: CalibrationMode, spanOverride?: boolean) => {
      const mode = modeOverride ?? calibration
      const useSpan = spanOverride ?? useViewportSpan
      setLoading(true)
      setError(null)
      try {
        const rep = await engine.analyzeChannel(nslc, {
          t0: useSpan && initialT0 !== null ? initialT0 : undefined,
          t1: useSpan && initialT1 !== null ? initialT1 : undefined,
          calibration: mode,
        })
        setReport(rep)
        if (isTauri()) {
          const titleIdent = `${rep.net}.${rep.sta}${rep.loc ? `.${rep.loc}` : ""} ${rep.band}`
          void getCurrentWindow()
            .setTitle(`QuakeNeko — ${titleIdent} ${t("analysis.window_title")}`)
            .catch(() => undefined)
        }
      } catch (err: unknown) {
        setError(err instanceof Error ? err.message : String(err))
      } finally {
        setLoading(false)
      }
    },
    [calibration, engine, initialT0, initialT1, nslc, t, useViewportSpan]
  )

  useEffect(() => {
    void runAnalysis()
  }, [runAnalysis])

  // Files dropped anywhere on the window: response files ask 暫時使用 or
  // 保存到響應庫 (the import then reruns the analysis through the responses
  // summary below); anything else is not for this window, and it says so.
  useEffect(() => {
    // Native file drops exist only in the desktop app.
    if (!isTauri()) {
      return undefined
    }
    let unlisten: (() => void) | null = null
    let disposed = false
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        const kind = event.payload.type
        if (kind === "enter" || kind === "over") {
          setDragging(!dropOwned.current)
          return
        }
        setDragging(false)
        if (kind !== "drop") {
          return
        }
        void routeAnalysisDrop(event.payload.paths, {
          engine,
          owned: dropOwned.current,
          askResponses: (paths) => {
            setDropNone(false)
            setDropPaths(paths)
          },
          noResponses: () => setDropNone(true),
        })
      })
      .then((fn) => {
        if (disposed) {
          fn()
        } else {
          unlisten = fn
        }
      })
      .catch(() => undefined)
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [engine])

  // The "not a response file" line goes after a few seconds.
  useEffect(() => {
    if (!dropNone) {
      return undefined
    }
    const timer = window.setTimeout(() => setDropNone(false), 6000)
    return () => window.clearTimeout(timer)
  }, [dropNone])

  // A response import, delete or clear in any window (this one's 儀器響應
  // dialog included) changes the summary: the analysis runs again with it.
  // The first summary, and the same one again from the notice hub, do not.
  const respKey = respSummary ? JSON.stringify(respSummary) : null
  const seenRespKey = useRef<string | null>(null)
  useEffect(() => {
    if (respKey === null) {
      return
    }
    const previous = seenRespKey.current
    seenRespKey.current = respKey
    if (previous !== null && previous !== respKey) {
      void runAnalysis()
    }
  }, [respKey, runAnalysis])

  const a = report?.analysis ?? null
  const tzLabel = zoneLabel(offsetSeconds)

  return (
    <div className="relative flex h-svh flex-col overflow-hidden bg-background text-ui text-foreground">
      {/* Top toolbar */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-panel px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <ActivityIcon className="size-4 shrink-0 text-accent" />
          <span className="font-mono text-ui-lg font-semibold">
            {report
              ? `${report.net}.${report.sta}${report.loc ? `.${report.loc}` : ""}.${report.band}`
              : nslc}
          </span>
          {report?.station_name ? (
            <span className="truncate text-muted-foreground">
              {report.station_name}
            </span>
          ) : null}
          {a ? (
            <>
              <span
                className={cn(
                  "rounded-[2px] px-1.5 py-0.5 text-micro font-medium",
                  a.triaxial
                    ? "border border-ok/50 bg-ok/10 text-foreground"
                    : "border border-warn/50 bg-warn/10 text-foreground"
                )}
              >
                {a.triaxial
                  ? t("analysis.badge_3comp")
                  : t("analysis.badge_1comp")}
              </span>
              <span className="font-mono text-ui-sm text-muted-foreground">
                {a.sample_rate.toFixed(0)} Hz · {a.duration_s.toFixed(1)} s
              </span>
            </>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {initialT0 !== null && initialT1 !== null && initialT1 > initialT0 ? (
            <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-ui-sm">
              <button
                type="button"
                tabIndex={0}
                className={cn(
                  "h-[calc(var(--control-h)+2px)] rounded-[2px] px-2 transition-colors",
                  useViewportSpan
                    ? "bg-raised font-medium text-foreground"
                    : "text-muted-foreground hover:text-foreground"
                )}
                onClick={() => {
                  setUseViewportSpan(true)
                  void runAnalysis(calibration, true)
                }}
              >
                {t("analysis.window_viewport")}
              </button>
              <button
                type="button"
                tabIndex={0}
                className={cn(
                  "h-[calc(var(--control-h)+2px)] rounded-[2px] px-2 transition-colors",
                  !useViewportSpan
                    ? "bg-raised font-medium text-foreground"
                    : "text-muted-foreground hover:text-foreground"
                )}
                onClick={() => {
                  setUseViewportSpan(false)
                  void runAnalysis(calibration, false)
                }}
              >
                {t("analysis.window_full")}
              </button>
            </div>
          ) : null}

          <select
            aria-label={t("analysis.calibration_mode")}
            value={calibration}
            onChange={(e) => {
              const next = e.target.value as CalibrationMode
              setCalibration(next)
              void runAnalysis(next)
            }}
            className={cn(
              "h-[calc(var(--control-h)+6px)] rounded-[3px] border border-border bg-background px-2 text-ui-sm text-foreground outline-none",
              FOCUS_RING
            )}
          >
            <option value="auto">{t("analysis.cal_auto")}</option>
            <option value="gdms">{t("analysis.cal_gdms")}</option>
          </select>

          <Button
            type="button"
            size="xs"
            variant="outline"
            data-open-responses="toolbar"
            aria-haspopup="dialog"
            className="h-[calc(var(--control-h)+6px)] gap-1 px-2 text-ui-sm"
            onClick={() => setResponsesOpen(true)}
          >
            <DatabaseIcon className="size-3.5" />
            {t("settings.responses_tab")}
          </Button>
          <Button
            type="button"
            size="xs"
            variant="default"
            disabled={loading || !report?.analysis}
            className="h-[calc(var(--control-h)+6px)] gap-1 px-2 text-ui-sm"
            onClick={() => setShareOpen(true)}
          >
            <ImageIcon className="size-3.5" />
            {t("analysis.share_btn")}
          </Button>
        </div>
      </header>

      {/* Main scrollable content */}
      <main data-scroll className="min-h-0 flex-1 overflow-y-auto p-3">
        {loading && !report ? (
          <div className="flex h-full items-center justify-center gap-2 text-muted-foreground">
            <Spinner className="size-4" />
            <span>{t("analysis.computing")}</span>
          </div>
        ) : error ? (
          <div className="mx-auto mt-12 max-w-lg rounded border border-danger/40 bg-danger/10 p-4 text-center">
            <p className="font-medium text-danger">{error}</p>
            <Button
              type="button"
              size="xs"
              variant="outline"
              className="mt-3"
              onClick={() => void runAnalysis()}
            >
              {t("catalog.retry")}
            </Button>
          </div>
        ) : report && a ? (
          <div className="mx-auto flex max-w-[1600px] flex-col gap-3">
            {/* Calibration status / warnings banner */}
            <div
              className={cn(
                "flex flex-wrap items-center justify-between gap-2 rounded-[4px] border px-3 py-2 text-ui-sm",
                report.calibrated
                  ? "border-ok/40 bg-ok/10"
                  : "border-warn/40 bg-warn/10"
              )}
            >
              <div className="flex min-w-0 items-center gap-2">
                {report.calibrated ? (
                  <CheckCircle2Icon className="size-4 shrink-0 text-ok" />
                ) : (
                  <AlertTriangleIcon className="size-4 shrink-0 text-warn" />
                )}
                <div className="min-w-0">
                  <span className="font-medium">
                    {report.calibrated
                      ? t("analysis.status_calibrated")
                      : t("analysis.status_uncalibrated")}
                  </span>
                  <span className="ml-2 font-mono text-micro text-muted-foreground">
                    {localStamp(report.start_epoch, offsetSeconds)} ~{" "}
                    {localClock(report.end_epoch, offsetSeconds)} ({tzLabel})
                  </span>
                  {report.warnings.length > 0 ? (
                    <p className="mt-0.5 text-ui-sm text-warn">
                      {report.warnings.join(" · ")}
                    </p>
                  ) : null}
                </div>
              </div>
              {respSummary ? (
                <span className="shrink-0 font-mono text-micro text-muted-foreground">
                  {fill(t("responses.inventory_badge"), {
                    stations: String(respSummary.station_count),
                    epochs: String(respSummary.epoch_count),
                  })}
                  {respSummary.temporary_epoch_count > 0 ? (
                    <span data-analysis-temporary-counts className="text-accent">
                      {" · "}
                      {fill(t("responses.temporary_counts"), {
                        epochs: String(respSummary.temporary_epoch_count),
                      })}
                    </span>
                  ) : null}
                </span>
              ) : null}
            </div>

            {/* Multi-country Seismic Intensity Cards */}
            <section className="grid grid-cols-2 gap-2 md:grid-cols-3 xl:grid-cols-5">
              <IntensityCard
                title={t("analysis.scale_cwa")}
                badge={a.cwa.class_label}
                badgeStyle={
                  INTENSITY_BADGE_STYLE[a.cwa.class_label] ??
                  INTENSITY_BADGE_STYLE["0"]!
                }
                primary={floor1(a.cwa.intensity)}
                sub={
                  a.cwa.uses_pgv
                    ? `PGV ${fmtNum(a.cwa.pgv_cm_s, 2)} cm/s`
                    : `PGA ${fmtNum(a.cwa.pga_gal, 2)} gal`
                }
              />
              <IntensityCard
                title={t("analysis.scale_jma")}
                badge={a.jma.class_label}
                badgeStyle={
                  INTENSITY_BADGE_STYLE[a.jma.class_label] ??
                  INTENSITY_BADGE_STYLE["0"]!
                }
                primary={floor1(a.jma.intensity)}
                sub={`a₀.₃ = ${fmtNum(a.jma.feature_acc_gal, 2)} gal`}
              />
              <IntensityCard
                title={t("analysis.scale_lpgm")}
                badge={String(a.lpgm.class_level)}
                badgeStyle={
                  LPGM_BADGE_STYLE[a.lpgm.class_level] ?? LPGM_BADGE_STYLE[0]!
                }
                primary={`${fmtNum(a.lpgm.max_sva_cm_s, 2)} cm/s`}
                sub="1.6–7.8 s Sva"
              />
              <IntensityCard
                title={t("analysis.scale_csis")}
                badge={a.csis.available ? a.csis.roman : "—"}
                badgeStyle={NEUTRAL_BADGE}
                primary={
                  a.csis.available
                    ? `${a.csis.intensity.toFixed(1)} (${a.csis.level})`
                    : t("analysis.rate_too_low")
                }
                sub={
                  a.csis.available
                    ? `${fmtNum(a.csis.pga_m_s2, 3)} m/s²`
                    : "fs > 20 Hz"
                }
              />
              <IntensityCard
                title={t("analysis.scale_mmi")}
                badge={a.mmi.roman}
                badgeStyle={NEUTRAL_BADGE}
                primary={a.mmi.intensity.toFixed(1)}
                sub={`PGA ${a.mmi.from_pga.toFixed(1)} / PGV ${a.mmi.from_pgv.toFixed(1)}`}
              />
            </section>

            {/* Dual-column analysis.jpg layout */}
            <section className="grid grid-cols-1 gap-3 lg:grid-cols-12">
              {/* Left column: Acc / Vel / Disp + PGA + PGV + JMA Realtime */}
              <div className="flex flex-col gap-2 rounded-[4px] border border-border bg-panel p-2.5 lg:col-span-7">
                <TriaxialWaveformCanvas
                  title={t("analysis.acc")}
                  unit="gal"
                  series={a.acc_plot}
                  startEpoch={report.start_epoch}
                  durationS={a.duration_s}
                  tzOffsetSeconds={offsetSeconds}
                  dark={dark}
                  showTopTicks
                />
                <TriaxialWaveformCanvas
                  title={t("analysis.vel")}
                  unit="cm/s"
                  series={a.vel_plot}
                  startEpoch={report.start_epoch}
                  durationS={a.duration_s}
                  tzOffsetSeconds={offsetSeconds}
                  dark={dark}
                />
                <TriaxialWaveformCanvas
                  title={t("analysis.disp")}
                  unit="cm"
                  series={a.disp_plot}
                  startEpoch={report.start_epoch}
                  durationS={a.duration_s}
                  tzOffsetSeconds={offsetSeconds}
                  dark={dark}
                />
                <AmplitudeBandCanvas
                  title={t("analysis.pga_series_title")}
                  peakLabel={`PGA ${fmtNum(a.cwa.pga_gal, 2)} gal  ${localClock(report.start_epoch + a.cwa.pga_time_s, offsetSeconds)}`}
                  unit="gal"
                  series={a.pga_plot}
                  durationS={a.duration_s}
                  startEpoch={report.start_epoch}
                  tzOffsetSeconds={offsetSeconds}
                  bands={CWA_PGA_BANDS}
                  dark={dark}
                />
                <AmplitudeBandCanvas
                  title={t("analysis.pgv_series_title")}
                  peakLabel={`PGV ${fmtNum(a.cwa.pgv_cm_s, 3)} cm/s  ${localClock(report.start_epoch + a.cwa.pgv_time_s, offsetSeconds)}`}
                  unit="cm/s"
                  series={a.pgv_plot}
                  durationS={a.duration_s}
                  startEpoch={report.start_epoch}
                  tzOffsetSeconds={offsetSeconds}
                  bands={a.cwa.uses_pgv ? CWA_PGV_BANDS : []}
                  note={
                    a.cwa.uses_pgv ? undefined : t("analysis.pgv_note_under_80")
                  }
                  dark={dark}
                />
                <AmplitudeBandCanvas
                  title={t("analysis.jma_rt_title")}
                  peakLabel={`JMA ${floor1(a.jma.intensity)} [${a.jma.class_label}]`}
                  unit="JMA"
                  series={a.jma_rt_plot}
                  durationS={a.duration_s}
                  startEpoch={report.start_epoch}
                  tzOffsetSeconds={offsetSeconds}
                  bands={JMA_RT_BANDS}
                  fixedYMax={7}
                  dark={dark}
                  showBottomTicks
                />
              </div>

              {/* Right column: FAS + Response Spectra (Sv/Sa) + Engineering Tabs (LPGM / HVSR / Husid) */}
              <div className="flex flex-col gap-3 lg:col-span-5">
                <div className="rounded-[4px] border border-border bg-panel p-2.5">
                  <LogSpectrumCanvas
                    title={t("analysis.fourier_title")}
                    subtitle={t("analysis.parzen_smoothing")}
                    xLabel={t("axis.frequency_hz")}
                    yLabel="cm/s (gal·s)"
                    xValues={a.fourier.freq_hz}
                    xMin={0.1}
                    xMax={Math.min(40, Math.max(2, 0.8 * a.sample_rate * 0.5))}
                    curves={[
                      {
                        label: "NS",
                        values: a.fourier.ns,
                        color: componentColors.ns,
                      },
                      {
                        label: "EW",
                        values: a.fourier.ew,
                        color: componentColors.ew,
                      },
                      {
                        label: "UD",
                        values: a.fourier.ud,
                        color: componentColors.ud,
                      },
                    ]}
                    dark={dark}
                    heightClass="h-[245px]"
                  />
                </div>

                <div className="rounded-[4px] border border-border bg-panel p-2.5">
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-ui-sm font-medium text-muted-foreground">
                      {t("analysis.response_spectra_heading")}
                    </span>
                    <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-micro">
                      <button
                        type="button"
                        tabIndex={0}
                        className={cn(
                          "h-[calc(var(--control-h)-2px)] rounded-[2px] px-2",
                          rsMode === "sv"
                            ? "bg-raised font-medium text-foreground"
                            : "text-muted-foreground"
                        )}
                        onClick={() => setRsMode("sv")}
                      >
                        Sv (cm/s)
                      </button>
                      <button
                        type="button"
                        tabIndex={0}
                        className={cn(
                          "h-[calc(var(--control-h)-2px)] rounded-[2px] px-2",
                          rsMode === "sa"
                            ? "bg-raised font-medium text-foreground"
                            : "text-muted-foreground"
                        )}
                        onClick={() => setRsMode("sa")}
                      >
                        Sa (gal)
                      </button>
                    </div>
                  </div>
                  <LogSpectrumCanvas
                    title={
                      rsMode === "sv"
                        ? t("analysis.sv_title")
                        : t("analysis.sa_title")
                    }
                    subtitle="h = 5%"
                    xLabel={t("axis.period_s")}
                    yLabel={rsMode === "sv" ? "cm/sec" : "gal"}
                    xValues={a.response_spectra.periods_s}
                    xMin={0.05}
                    xMax={20}
                    curves={
                      rsMode === "sv"
                        ? [
                            {
                              label: "NS",
                              values: a.response_spectra.sv_ns,
                              color: componentColors.ns,
                            },
                            {
                              label: "EW",
                              values: a.response_spectra.sv_ew,
                              color: componentColors.ew,
                            },
                            {
                              label: "UD",
                              values: a.response_spectra.sv_ud,
                              color: componentColors.ud,
                            },
                            {
                              label: t("analysis.horizontal"),
                              values: a.response_spectra.sv_h,
                              color: token(
                                dark ? "dark" : "light",
                                "--foreground"
                              ),
                              width: 2,
                            },
                          ]
                        : [
                            {
                              label: "NS",
                              values: a.response_spectra.sa_ns_gal,
                              color: componentColors.ns,
                            },
                            {
                              label: "EW",
                              values: a.response_spectra.sa_ew_gal,
                              color: componentColors.ew,
                            },
                            {
                              label: "UD",
                              values: a.response_spectra.sa_ud_gal,
                              color: componentColors.ud,
                            },
                            {
                              label: t("analysis.horizontal"),
                              values: a.response_spectra.sa_h_gal,
                              color: token(
                                dark ? "dark" : "light",
                                "--foreground"
                              ),
                              width: 2,
                            },
                          ]
                    }
                    dark={dark}
                    heightClass="h-[245px]"
                  />
                </div>

                {/* Extra Engineering Analyses: LPGM / HVSR / Husid */}
                <div className="rounded-[4px] border border-border bg-panel p-2.5">
                  <div className="mb-2 flex items-center justify-between gap-2">
                    <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-micro">
                      {(
                        [
                          ["lpgm", t("analysis.tab_lpgm")],
                          ["hvsr", t("analysis.tab_hvsr")],
                          ["husid", t("analysis.tab_husid")],
                        ] as const
                      ).map(([id, label]) => (
                        <button
                          tabIndex={0}
                          key={id}
                          type="button"
                          className={cn(
                            "h-[calc(var(--control-h)-2px)] rounded-[2px] px-2",
                            engTab === id
                              ? "bg-raised font-medium text-foreground"
                              : "text-muted-foreground"
                          )}
                          onClick={() => setEngTab(id)}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>

                  {engTab === "lpgm" ? (
                    <>
                      <LpgmSpectrumCanvas
                        title={`${t("analysis.scale_lpgm")} Sva (1.6–7.8 s, h = 5%)`}
                        periods={a.lpgm.periods_s}
                        sva={a.lpgm.sva_cm_s}
                        dark={dark}
                        classLabel={(level) =>
                          fill(t("analysis.lpgm_class"), { n: String(level) })
                        }
                      />
                      <div className="mt-2 grid grid-cols-7 gap-1 text-center font-mono text-micro">
                        {a.lpgm.sva_by_band.map((sva, idx) => {
                          const cls = a.lpgm.class_by_band[idx] ?? 0
                          const st =
                            LPGM_BADGE_STYLE[cls] ?? LPGM_BADGE_STYLE[0]!
                          return (
                            <div
                              key={idx}
                              className="rounded-[3px] border border-border/70 bg-background/60 p-1"
                            >
                              <div className="text-micro text-muted-foreground">
                                {idx + 1}s
                              </div>
                              <div
                                className="mx-auto my-0.5 inline-flex h-5 w-5 items-center justify-center rounded text-ui-sm font-bold"
                                style={{
                                  backgroundColor: st.bg,
                                  color: st.fg,
                                }}
                              >
                                {cls}
                              </div>
                              <div className="text-micro text-muted-foreground">
                                {fmtNum(sva, 1)}
                              </div>
                            </div>
                          )
                        })}
                      </div>
                    </>
                  ) : engTab === "hvsr" ? (
                    <LogSpectrumCanvas
                      title={t("analysis.hvsr_title")}
                      subtitle={
                        a.engineering.hvsr_f0_hz !== null
                          ? `f₀ = ${a.engineering.hvsr_f0_hz.toFixed(2)} Hz (A₀ = ${(a.engineering.hvsr_a0 ?? 0).toFixed(2)})`
                          : t("analysis.hvsr_need_3comp")
                      }
                      xLabel={t("axis.frequency_hz")}
                      yLabel="H / V"
                      xValues={a.fourier.freq_hz}
                      xMin={0.1}
                      xMax={Math.min(
                        25,
                        Math.max(2, 0.8 * a.sample_rate * 0.5)
                      )}
                      yLog={false}
                      markerX={a.engineering.hvsr_f0_hz}
                      markerLabel={
                        a.engineering.hvsr_f0_hz !== null
                          ? `f₀ ${a.engineering.hvsr_f0_hz.toFixed(2)} Hz`
                          : undefined
                      }
                      curves={[
                        {
                          label: "H/V",
                          values: a.fourier.hvsr,
                          color: token(dark ? "dark" : "light", "--trace"),
                          width: 1.8,
                        },
                      ]}
                      dark={dark}
                      heightClass="h-[220px]"
                    />
                  ) : (
                    <HusidCanvas
                      title={`${t("analysis.husid_title")} · D₅₋₉₅ = ${a.engineering.d_5_95_s.toFixed(2)} s`}
                      series={a.husid_plot}
                      durationS={a.duration_s}
                      t5={a.engineering.t_5_s}
                      t75={a.engineering.t_75_s}
                      t95={a.engineering.t_95_s}
                      dark={dark}
                    />
                  )}
                </div>
              </div>
            </section>

            {/* Bottom detailed tables */}
            <section className="grid grid-cols-1 gap-3 xl:grid-cols-12">
              {/* Ground motion comparison table */}
              <div className="rounded-[4px] border border-border bg-panel p-3 xl:col-span-7">
                <h3 className="mb-2 text-ui font-semibold">
                  {t("analysis.gm_table_title")}
                </h3>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse font-mono text-ui-sm">
                    <thead>
                      <tr className="border-b border-border text-left text-micro text-muted-foreground">
                        <th className="py-1 pr-2 font-sans">
                          {t("analysis.col_standard")}
                        </th>
                        <th className="px-2 py-1 text-right">NS</th>
                        <th className="px-2 py-1 text-right">EW</th>
                        <th className="px-2 py-1 text-right">UD</th>
                        <th className="py-1 pl-2 text-right font-sans">
                          {t("analysis.col_vector")}
                        </th>
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-border/50">
                      <GmRow
                        label="CWA PGA (gal)"
                        peaks={a.cwa.max_acc}
                        vec={a.cwa.pga_gal}
                      />
                      <GmRow
                        label="CWA PGV (cm/s)"
                        peaks={a.cwa.max_vel}
                        vec={a.cwa.pgv_cm_s}
                      />
                      <GmRow
                        label="CWA PGD (cm)"
                        peaks={a.cwa.max_disp}
                        vec={a.cwa.pgd_cm}
                      />
                      <GmRow
                        label="JMA / NIED PGA (gal)"
                        peaks={a.jma.max_acc}
                        vec={a.jma.pga_gal}
                      />
                      <GmRow
                        label="JMA / NIED PGV (cm/s)"
                        peaks={a.jma.max_vel}
                        vec={a.jma.pgv_cm_s}
                      />
                      <GmRow
                        label="JMA PGD (cm)"
                        peaks={a.jma.max_disp}
                        vec={a.jma.pgd_cm}
                      />
                      {a.csis.available ? (
                        <>
                          <GmRow
                            label="CSIS PGA (m/s²)"
                            peaks={a.csis.max_acc_m_s2}
                            vec={a.csis.pga_m_s2}
                          />
                          <GmRow
                            label="CSIS PGV (m/s)"
                            peaks={a.csis.max_vel_m_s}
                            vec={a.csis.pgv_m_s}
                          />
                        </>
                      ) : null}
                    </tbody>
                  </table>
                </div>
              </div>

              {/* Engineering Parameters + Tier Durations */}
              <div className="flex flex-col gap-3 xl:col-span-5">
                <div className="rounded-[4px] border border-border bg-panel p-3">
                  <h3 className="mb-2 text-ui font-semibold">
                    {t("analysis.eng_table_title")}
                  </h3>
                  <div className="grid grid-cols-2 gap-x-4 gap-y-1.5 font-mono text-ui-sm">
                    <Kv
                      k={t("analysis.arias_intensity")}
                      v={`${fmtNum(a.engineering.arias_total_m_s, 4)} m/s`}
                    />
                    <Kv
                      k="CAV"
                      v={`${fmtNum(a.engineering.cav_cm_s, 2)} cm/s (${fmtNum(a.engineering.cav_g_s, 3)} g·s)`}
                    />
                    <Kv
                      k="D₅₋₉₅ / D₅₋₇₅"
                      v={`${a.engineering.d_5_95_s.toFixed(2)} s / ${a.engineering.d_5_75_s.toFixed(2)} s`}
                    />
                    <Kv
                      k={t("analysis.rms_acc")}
                      v={`${fmtNum(a.engineering.rms_acc_gal, 2)} gal`}
                    />
                    <Kv
                      k={`${t("analysis.bracketed_duration")} ≥ 5 gal`}
                      v={`${a.engineering.bracketed_5gal_s.toFixed(2)} s`}
                    />
                    <Kv
                      k={`${t("analysis.bracketed_duration")} ≥ 0.05g`}
                      v={`${a.engineering.bracketed_005g_s.toFixed(2)} s`}
                    />
                    <Kv
                      k={`${t("analysis.dominant_freq")} (NS/EW/UD)`}
                      v={`${a.engineering.dominant_freq_hz.ns.toFixed(2)} / ${a.engineering.dominant_freq_hz.ew.toFixed(2)} / ${a.engineering.dominant_freq_hz.ud.toFixed(2)} Hz`}
                    />
                    <Kv
                      k="HVSR f₀ / A₀"
                      v={
                        a.engineering.hvsr_f0_hz !== null
                          ? `${a.engineering.hvsr_f0_hz.toFixed(2)} Hz / ${(a.engineering.hvsr_a0 ?? 0).toFixed(2)}`
                          : "—"
                      }
                    />
                  </div>
                </div>

                <div className="rounded-[4px] border border-border bg-panel p-3">
                  <h3 className="mb-2 text-ui font-semibold">
                    {t("analysis.duration_table_title")}
                  </h3>
                  <div className="grid grid-cols-5 gap-1 font-mono text-micro">
                    {a.durations.map((d) => {
                      const st =
                        INTENSITY_BADGE_STYLE[d.level] ??
                        INTENSITY_BADGE_STYLE["0"]!
                      return (
                        <div
                          key={d.level}
                          className="rounded-[3px] border border-border/60 bg-background/50 p-1.5"
                        >
                          <div className="flex items-center justify-between">
                            <span
                              className="inline-flex h-4 min-w-5 items-center justify-center rounded px-1 text-micro font-bold"
                              style={{ backgroundColor: st.bg, color: st.fg }}
                            >
                              {d.level}
                            </span>
                          </div>
                          <div className="mt-1 text-muted-foreground">
                            CWA {d.cwa_s.toFixed(1)}s
                          </div>
                          <div className="text-muted-foreground">
                            JMA {d.jma_s.toFixed(1)}s
                          </div>
                        </div>
                      )
                    })}
                  </div>
                </div>
              </div>
            </section>

            {/* Response & Epoch Audit Table */}
            <section className="rounded-[4px] border border-border bg-panel p-3">
              <div className="mb-2 flex items-center justify-between">
                <h3 className="text-ui font-semibold">
                  {t("analysis.resp_table_title")}
                </h3>
                <span className="font-mono text-micro text-muted-foreground">
                  {fill(t("analysis.deconv_params"), {
                    pre_filt: (report.components[0]?.pre_filt ?? [])
                      .map((v) => v.toFixed(2))
                      .join(", "),
                    water_level: String(
                      report.components[0]?.water_level_db ?? 60
                    ),
                  })}
                </span>
              </div>
              <div className="overflow-x-auto">
                <table className="w-full border-collapse font-mono text-ui-sm">
                  <thead>
                    <tr className="border-b border-border text-left text-micro text-muted-foreground">
                      <th className="py-1 pr-2 font-sans">
                        {t("analysis.resp_col_axis")}
                      </th>
                      <th className="px-2 py-1">NSLC</th>
                      <th className="px-2 py-1 font-sans">
                        {t("analysis.resp_col_status")}
                      </th>
                      <th className="px-2 py-1 font-sans">
                        {t("analysis.resp_col_file")}
                      </th>
                      <th className="px-2 py-1 font-sans">
                        {t("analysis.resp_col_epoch")}
                      </th>
                      <th className="px-2 py-1 font-sans">
                        {t("analysis.resp_col_units")}
                      </th>
                      <th className="py-1 pl-2 text-right font-sans">
                        {t("analysis.resp_col_sensitivity")}
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border/50">
                    {report.components
                      .filter((c) => c.status !== "absent")
                      .map((c) => (
                        <tr key={c.axis}>
                          <td className="py-1 pr-2 font-semibold">{c.axis}</td>
                          <td className="px-2 py-1">{c.nslc}</td>
                          <td className="px-2 py-1">
                            <span
                              className={cn(
                                "rounded-[2px] px-1.5 py-0.5 text-micro",
                                c.calibrated
                                  ? "border border-ok/50 bg-ok/10 text-foreground"
                                  : "border border-warn/50 bg-warn/10 text-foreground"
                              )}
                            >
                              {c.status}
                            </span>
                          </td>
                          <td className="px-2 py-1 text-muted-foreground">
                            {c.source_file
                              ? fill(t("analysis.resp_file_stages"), {
                                  file: c.source_file,
                                  format: c.format,
                                  n: String(c.stage_count),
                                })
                              : "—"}
                          </td>
                          <td className="px-2 py-1 text-muted-foreground">
                            {c.epoch_start !== null
                              ? `${localStamp(c.epoch_start, offsetSeconds)} ~ ${
                                  c.epoch_end !== null
                                    ? localStamp(c.epoch_end, offsetSeconds)
                                    : "∞"
                                }`
                              : c.available_epochs.length > 0
                                ? c.available_epochs
                                    .slice(0, 2)
                                    .map(
                                      (e) =>
                                        `${localStamp(e.start, offsetSeconds)}~${
                                          e.end !== null
                                            ? localStamp(e.end, offsetSeconds)
                                            : "∞"
                                        }`
                                    )
                                    .join("; ")
                                : "—"}
                          </td>
                          <td className="px-2 py-1">{c.input_units || "—"}</td>
                          <td className="py-1 pl-2 text-right">
                            {fmtSci(c.sensitivity)}
                          </td>
                        </tr>
                      ))}
                  </tbody>
                </table>
              </div>
            </section>
          </div>
        ) : report ? (
          <div className="mx-auto mt-6 flex max-w-2xl flex-col gap-4 rounded-[6px] border-2 border-dashed border-warn/45 bg-panel/80 p-6">
            <div className="flex items-start gap-3">
              <AlertTriangleIcon className="mt-0.5 size-6 shrink-0 text-warn" />
              <div className="min-w-0 flex-1">
                <h2 className="text-[15px] font-semibold text-foreground">
                  {report.components.some((c) => c.status === "out_of_range")
                    ? t("analysis.out_of_range_title")
                    : t("analysis.missing_resp_title")}
                </h2>
                <p className="mt-1 text-ui text-muted-foreground">
                  {t("analysis.missing_resp_desc")}
                </p>
                <p className="mt-1 font-mono text-ui-sm text-muted-foreground">
                  {t("analysis.waveform_time")}:{" "}
                  {localStamp(report.start_epoch, offsetSeconds)} ~{" "}
                  {localClock(report.end_epoch, offsetSeconds)} ({tzLabel})
                </p>
              </div>
            </div>

            <div className="rounded-[4px] border border-border bg-background/70 p-3 font-mono text-ui-sm">
              <div className="flex flex-col gap-2">
                {report.components
                  .filter((c) => c.status !== "absent")
                  .map((c) => (
                    <div
                      key={c.axis}
                      className="flex flex-col gap-0.5 border-b border-border/50 pb-2 last:border-b-0 last:pb-0"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <span className="font-semibold text-foreground">
                          {c.axis} · {c.nslc}
                        </span>
                        <span className="inline-flex items-center gap-1">
                          {c.temporary_response ? (
                            <span
                              data-analysis-temporary-response
                              className="rounded-[2px] border border-accent/50 bg-accent/10 px-1.5 py-px font-sans text-micro text-foreground"
                            >
                              {t("responses.temporary_response")}
                            </span>
                          ) : null}
                          <span
                            className={cn(
                              "rounded-[2px] border px-1.5 py-px text-micro",
                              c.calibrated
                                ? "border-ok/50 bg-ok/10 text-foreground"
                                : "border-warn/50 bg-warn/10 text-foreground"
                            )}
                          >
                            {c.status}
                          </span>
                        </span>
                      </div>
                      {c.note ? (
                        <span className="font-sans text-ui-sm text-muted-foreground">
                          {c.note}
                        </span>
                      ) : null}
                      {c.available_epochs.length > 0 ? (
                        <div className="mt-0.5 text-micro text-warn">
                          <span>{t("analysis.available_epochs")}: </span>
                          {c.available_epochs
                            .map((ep) => {
                              const s = localStamp(ep.start, 0).slice(0, 10)
                              const e =
                                ep.end !== null
                                  ? localStamp(ep.end, 0).slice(0, 10)
                                  : t("responses.epoch_open")
                              return `${s} ~ ${e} (${ep.source_file})`
                            })
                            .join(" · ")}
                        </div>
                      ) : null}
                    </div>
                  ))}
              </div>
            </div>

            <div className="flex flex-col items-center gap-3 rounded-[4px] border border-border/80 bg-background/50 px-4 py-5 text-center">
              <UploadIcon className="size-6 text-accent" />
              <p className="text-ui font-medium text-foreground">
                {t("analysis.missing_resp_drop_hint")}
              </p>
              <Button
                type="button"
                size="sm"
                variant="default"
                data-open-responses="missing"
                aria-haspopup="dialog"
                className="gap-1.5"
                onClick={() => setResponsesOpen(true)}
              >
                <DatabaseIcon className="size-3.5" />
                {t("settings.responses_tab")}
              </Button>
            </div>

            <p className="text-center text-ui-sm text-muted-foreground">
              {t("analysis.missing_resp_gdms_hint")}
            </p>
          </div>
        ) : null}
      </main>

      {responsesOpen ? (
        <ResponsesDialog
          engine={engine}
          t={t}
          onClose={() => setResponsesOpen(false)}
        />
      ) : null}

      {dragging ? (
        <div
          data-analysis-drop-target
          className="pointer-events-none absolute inset-2 z-40 flex items-center justify-center rounded-[6px] border-2 border-dashed border-accent bg-accent/10"
        >
          <p className="flex items-center gap-2 rounded-[4px] border border-border bg-panel px-3 py-2 text-ui font-medium text-foreground">
            <UploadIcon className="size-4 text-accent" />
            {t("analysis.drop_release")}
          </p>
        </div>
      ) : null}

      {dropNone ? (
        <p
          role="status"
          data-analysis-drop-none
          className="absolute bottom-3 left-1/2 z-40 -translate-x-1/2 rounded-[4px] border border-warn/50 bg-panel px-3 py-1.5 text-ui-sm text-foreground"
        >
          {t("analysis.drop_no_response")}
        </p>
      ) : null}

      {dropPaths !== null ? (
        <ResponseImportDialog
          paths={dropPaths}
          engine={engine}
          t={t}
          onClose={() => setDropPaths(null)}
        />
      ) : null}

      {shareOpen && report && a ? (
        <AnalysisShareModal
          engine={engine}
          report={report}
          analysis={a}
          locale={locale}
          onClose={() => setShareOpen(false)}
        />
      ) : null}
    </div>
  )
}

/**
 * Settings → 儀器響應 in this window: the same section, so the frontend has
 * one response import. The analysis window has no workspace, so no Settings
 * modal of its own, and the main window may be another mode's or hidden.
 */
function ResponsesDialog({
  engine,
  t,
  onClose,
}: {
  engine: EngineClient
  t: (key: string) => string
  onClose: () => void
}) {
  return (
    <Dialog
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
      size="lg"
      data-modal="responses"
    >
      <div className="mb-3 flex items-center justify-between gap-2">
        <DialogTitle>{t("settings.responses_tab")}</DialogTitle>
        <DialogClose
          data-ui="control"
          aria-label={t("action.close")}
          className={buttonVariants({ variant: "ghost", size: "xs" })}
        >
          {t("action.close")}
        </DialogClose>
      </div>
      <ResponsesSettingsSection engine={engine} t={t} />
    </Dialog>
  )
}

function IntensityCard({
  title,
  badge,
  badgeStyle,
  primary,
  sub,
}: {
  title: string
  badge: string
  badgeStyle: { bg: string; fg: string }
  primary: string
  sub: string
}) {
  return (
    <div className="flex items-center gap-2.5 rounded-[4px] border border-border bg-panel p-2.5">
      <div
        className="flex h-11 w-11 shrink-0 items-center justify-center rounded-[4px] font-mono text-[17px] font-bold"
        style={{ backgroundColor: badgeStyle.bg, color: badgeStyle.fg }}
      >
        {badge}
      </div>
      <div className="min-w-0 flex-1">
        <div className="truncate text-micro font-medium text-muted-foreground">
          {title}
        </div>
        <div className="truncate font-mono text-[15px] font-semibold">
          {primary}
        </div>
        <div className="truncate font-mono text-micro text-muted-foreground">
          {sub}
        </div>
      </div>
    </div>
  )
}

/** One row of peaks, each with four significant digits (`formatSignificant`). */
function GmRow({
  label,
  peaks,
  vec,
}: {
  label: string
  peaks: { ns: number; ew: number; ud: number }
  vec: number
}) {
  return (
    <tr>
      <td className="py-1 pr-2 font-sans text-muted-foreground">{label}</td>
      <td className="px-2 py-1 text-right">{formatSignificant(peaks.ns)}</td>
      <td className="px-2 py-1 text-right">{formatSignificant(peaks.ew)}</td>
      <td className="px-2 py-1 text-right">{formatSignificant(peaks.ud)}</td>
      <td className="py-1 pl-2 text-right font-semibold text-foreground">
        {formatSignificant(vec)}
      </td>
    </tr>
  )
}

function Kv({ k, v }: { k: string; v: string }) {
  return (
    <div className="flex flex-col border-b border-border/40 pb-1">
      <span className="font-sans text-micro text-muted-foreground">{k}</span>
      <span className="truncate text-foreground">{v}</span>
    </div>
  )
}
