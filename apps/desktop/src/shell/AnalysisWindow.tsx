import { useCallback, useEffect, useMemo, useState } from "react"
import { getCurrentWebview } from "@tauri-apps/api/webview"
import { getCurrentWindow } from "@tauri-apps/api/window"
import {
  ActivityIcon,
  AlertTriangleIcon,
  CheckCircle2Icon,
  FolderInputIcon,
  FolderOpenIcon,
  ImageIcon,
  UploadIcon,
} from "lucide-react"

import { useTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  CalibrationMode,
  ChannelAnalysisReport,
  EngineClient,
  ResponseInventorySummary,
} from "@/engine/client.ts"
import { localClock, localStamp } from "@/event/format.ts"
import { fill, readLocale, translate } from "@/i18n/index.ts"
import { cn } from "cn"
import {
  AmplitudeBandCanvas,
  HusidCanvas,
  LogSpectrumCanvas,
  LpgmSpectrumCanvas,
  TriaxialWaveformCanvas,
  type TierBand,
} from "./AnalysisCharts.tsx"
import { AnalysisShareModal } from "./AnalysisShareModal.tsx"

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

const LPGM_BADGE_STYLE: Record<number, { bg: string; fg: string }> = {
  0: { bg: "#64748b", fg: "#ffffff" },
  1: { bg: "#3b82f6", fg: "#ffffff" },
  2: { bg: "#eab308", fg: "#0f172a" },
  3: { bg: "#f97316", fg: "#ffffff" },
  4: { bg: "#dc2626", fg: "#ffffff" },
}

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

function useIsDark(): boolean {
  const { theme } = useTheme()
  const [sysDark, setSysDark] = useState(
    () => window.matchMedia("(prefers-color-scheme: dark)").matches
  )
  useEffect(() => {
    const m = window.matchMedia("(prefers-color-scheme: dark)")
    const on = () => setSysDark(m.matches)
    m.addEventListener("change", on)
    return () => m.removeEventListener("change", on)
  }, [])
  if (theme === "light") {
    return false
  }
  if (theme === "dark") {
    return true
  }
  return sysDark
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
  const locale = useMemo(() => readLocale(), [])
  const t = useCallback((key: string) => translate(locale, key), [locale])
  const { offsetSeconds, zone } = useTimeZone()
  const dark = useIsDark()

  const [calibration, setCalibration] = useState<CalibrationMode>("auto")
  const [useViewportSpan, setUseViewportSpan] = useState(
    initialT0 !== null && initialT1 !== null && initialT1 > initialT0
  )
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [report, setReport] = useState<ChannelAnalysisReport | null>(null)
  const [respSummary, setRespSummary] =
    useState<ResponseInventorySummary | null>(null)
  const [dragging, setDragging] = useState(false)
  const [shareOpen, setShareOpen] = useState(false)
  const [rsMode, setRsMode] = useState<"sv" | "sa">("sv")
  const [engTab, setEngTab] = useState<"lpgm" | "hvsr" | "husid">("lpgm")

  const runAnalysis = useCallback(
    async (modeOverride?: CalibrationMode, spanOverride?: boolean) => {
      const mode = modeOverride ?? calibration
      const useSpan = spanOverride ?? useViewportSpan
      setLoading(true)
      setError(null)
      try {
        const [rep, sum] = await Promise.all([
          engine.analyzeChannel(nslc, {
            t0: useSpan && initialT0 !== null ? initialT0 : undefined,
            t1: useSpan && initialT1 !== null ? initialT1 : undefined,
            calibration: mode,
          }),
          engine.getResponsesSummary().catch(() => null),
        ])
        setReport(rep)
        if (sum) {
          setRespSummary(sum)
        }
        const titleIdent = `${rep.net}.${rep.sta}${rep.loc ? `.${rep.loc}` : ""} ${rep.band}`
        void getCurrentWindow()
          .setTitle(`QuakeNeko — ${titleIdent} ${t("analysis.window_title")}`)
          .catch(() => undefined)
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

  // Native drag-and-drop response files directly onto this analysis window.
  useEffect(() => {
    let unlisten: (() => void) | null = null
    let disposed = false
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (event.payload.type === "enter" || event.payload.type === "over") {
          setDragging(true)
        } else if (event.payload.type === "leave") {
          setDragging(false)
        } else if (event.payload.type === "drop") {
          setDragging(false)
          const paths = event.payload.paths
          if (paths.length > 0) {
            void engine
              .importResponseFiles(paths)
              .then((sum) => {
                setRespSummary(sum)
                return runAnalysis("auto")
              })
              .catch((err: unknown) => {
                setError(err instanceof Error ? err.message : String(err))
              })
          }
        }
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
  }, [engine, runAnalysis])

  async function handlePickImportFiles() {
    try {
      const sum = await engine.pickAndImportResponseFiles()
      if (sum) {
        setRespSummary(sum)
        await runAnalysis("auto")
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  async function handlePickImportFolders() {
    try {
      const sum = await engine.pickAndImportResponseFolders()
      if (sum) {
        setRespSummary(sum)
        await runAnalysis("auto")
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  const a = report?.analysis ?? null
  const tzLabel = zone === "utc" ? "UTC" : "UTC+8"

  return (
    <div className="relative flex h-svh flex-col overflow-hidden bg-background text-[12px] text-foreground">
      {dragging ? (
        <div className="pointer-events-none fixed inset-0 z-50 flex flex-col items-center justify-center gap-2 border-2 border-dashed border-accent bg-background/85 backdrop-blur-sm">
          <UploadIcon className="size-8 text-accent" />
          <p className="text-[14px] font-medium text-foreground">
            {t("responses.drop_hint")}
          </p>
        </div>
      ) : null}

      {/* Top toolbar */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-panel px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <ActivityIcon className="size-4 shrink-0 text-accent" />
          <span className="font-mono text-[13px] font-semibold">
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
                  "rounded-[2px] px-1.5 py-0.5 text-[10px] font-medium",
                  a.triaxial
                    ? "bg-emerald-500/15 text-emerald-400"
                    : "bg-amber-500/15 text-amber-400"
                )}
              >
                {a.triaxial
                  ? t("analysis.badge_3comp")
                  : t("analysis.badge_1comp")}
              </span>
              <span className="font-mono text-[11px] text-muted-foreground">
                {a.sample_rate.toFixed(0)} Hz · {a.duration_s.toFixed(1)} s
              </span>
            </>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          {initialT0 !== null && initialT1 !== null && initialT1 > initialT0 ? (
            <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-[11px]">
              <button
                type="button"
                className={cn(
                  "h-6 rounded-[2px] px-2 transition-colors",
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
                className={cn(
                  "h-6 rounded-[2px] px-2 transition-colors",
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
            className="h-7 rounded-[3px] border border-border bg-background px-2 text-[11px] text-foreground outline-none focus:border-accent"
          >
            <option value="auto">{t("analysis.cal_auto")}</option>
            <option value="gdms">{t("analysis.cal_gdms")}</option>
          </select>

          <Button
            type="button"
            size="xs"
            variant="outline"
            className="h-7 gap-1 px-2 text-[11px]"
            onClick={() => void handlePickImportFiles()}
          >
            <UploadIcon className="size-3.5" />
            {t("responses.import")}
          </Button>
          <Button
            type="button"
            size="xs"
            variant="outline"
            className="h-7 gap-1 px-2 text-[11px]"
            onClick={() => void handlePickImportFolders()}
          >
            <FolderInputIcon className="size-3.5" />
            {t("responses.import_folder")}
          </Button>
          <Button
            type="button"
            size="xs"
            variant="default"
            disabled={loading || !report?.analysis}
            className="h-7 gap-1 px-2 text-[11px]"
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
                "flex flex-wrap items-center justify-between gap-2 rounded-[4px] border px-3 py-2 text-[11px]",
                report.calibrated
                  ? "border-emerald-500/30 bg-emerald-500/10"
                  : "border-amber-500/40 bg-amber-500/10"
              )}
            >
              <div className="flex min-w-0 items-center gap-2">
                {report.calibrated ? (
                  <CheckCircle2Icon className="size-4 shrink-0 text-emerald-400" />
                ) : (
                  <AlertTriangleIcon className="size-4 shrink-0 text-amber-400" />
                )}
                <div className="min-w-0">
                  <span className="font-medium">
                    {report.calibrated
                      ? t("analysis.status_calibrated")
                      : t("analysis.status_uncalibrated")}
                  </span>
                  <span className="ml-2 font-mono text-[10px] text-muted-foreground">
                    {localStamp(report.start_epoch, offsetSeconds)} ~{" "}
                    {localClock(report.end_epoch, offsetSeconds)} ({tzLabel})
                  </span>
                  {report.warnings.length > 0 ? (
                    <p className="mt-0.5 text-[11px] text-amber-300">
                      {report.warnings.join(" · ")}
                    </p>
                  ) : null}
                </div>
              </div>
              {respSummary ? (
                <span className="shrink-0 font-mono text-[10px] text-muted-foreground">
                  {fill(t("responses.inventory_badge"), {
                    stations: String(respSummary.station_count),
                    epochs: String(respSummary.epoch_count),
                  })}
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
                badgeStyle={{ bg: "#334155", fg: "#ffffff" }}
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
                badgeStyle={{ bg: "#0f766e", fg: "#ffffff" }}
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
                    subtitle="0.4 Hz Parzen smoothing"
                    xLabel="Frequency (Hz)"
                    yLabel="cm/s (gal·s)"
                    xValues={a.fourier.freq_hz}
                    xMin={0.1}
                    xMax={Math.min(40, Math.max(2, 0.8 * a.sample_rate * 0.5))}
                    curves={[
                      { label: "NS", values: a.fourier.ns, color: "#ef4444" },
                      { label: "EW", values: a.fourier.ew, color: "#22c55e" },
                      { label: "UD", values: a.fourier.ud, color: "#3b82f6" },
                    ]}
                    dark={dark}
                    heightClass="h-[245px]"
                  />
                </div>

                <div className="rounded-[4px] border border-border bg-panel p-2.5">
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="text-[11px] font-medium text-muted-foreground">
                      {t("analysis.response_spectra_heading")}
                    </span>
                    <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-[10px]">
                      <button
                        type="button"
                        className={cn(
                          "h-5 rounded-[2px] px-2",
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
                        className={cn(
                          "h-5 rounded-[2px] px-2",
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
                    xLabel="Period (sec)"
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
                              color: "#ef4444",
                            },
                            {
                              label: "EW",
                              values: a.response_spectra.sv_ew,
                              color: "#22c55e",
                            },
                            {
                              label: "UD",
                              values: a.response_spectra.sv_ud,
                              color: "#3b82f6",
                            },
                            {
                              label: "Horizon",
                              values: a.response_spectra.sv_h,
                              color: dark ? "#f8fafc" : "#0f172a",
                              width: 2,
                            },
                          ]
                        : [
                            {
                              label: "NS",
                              values: a.response_spectra.sa_ns_gal,
                              color: "#ef4444",
                            },
                            {
                              label: "EW",
                              values: a.response_spectra.sa_ew_gal,
                              color: "#22c55e",
                            },
                            {
                              label: "UD",
                              values: a.response_spectra.sa_ud_gal,
                              color: "#3b82f6",
                            },
                            {
                              label: "Horizon",
                              values: a.response_spectra.sa_h_gal,
                              color: dark ? "#f8fafc" : "#0f172a",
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
                    <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-[10px]">
                      {(
                        [
                          ["lpgm", t("analysis.tab_lpgm")],
                          ["hvsr", t("analysis.tab_hvsr")],
                          ["husid", t("analysis.tab_husid")],
                        ] as const
                      ).map(([id, label]) => (
                        <button
                          key={id}
                          type="button"
                          className={cn(
                            "h-5 rounded-[2px] px-2",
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
                      />
                      <div className="mt-2 grid grid-cols-7 gap-1 text-center font-mono text-[10px]">
                        {a.lpgm.sva_by_band.map((sva, idx) => {
                          const cls = a.lpgm.class_by_band[idx] ?? 0
                          const st =
                            LPGM_BADGE_STYLE[cls] ?? LPGM_BADGE_STYLE[0]!
                          return (
                            <div
                              key={idx}
                              className="rounded-[3px] border border-border/70 bg-background/60 p-1"
                            >
                              <div className="text-[9px] text-muted-foreground">
                                {idx + 1}s
                              </div>
                              <div
                                className="mx-auto my-0.5 inline-flex h-5 w-5 items-center justify-center rounded text-[11px] font-bold"
                                style={{
                                  backgroundColor: st.bg,
                                  color: st.fg,
                                }}
                              >
                                {cls}
                              </div>
                              <div className="text-[9px] text-muted-foreground">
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
                      xLabel="Frequency (Hz)"
                      yLabel="H / V"
                      xValues={a.fourier.freq_hz}
                      xMin={0.1}
                      xMax={Math.min(25, Math.max(2, 0.8 * a.sample_rate * 0.5))}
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
                          color: "#38bdf8",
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
                <h3 className="mb-2 text-[12px] font-semibold">
                  {t("analysis.gm_table_title")}
                </h3>
                <div className="overflow-x-auto">
                  <table className="w-full border-collapse font-mono text-[11px]">
                    <thead>
                      <tr className="border-b border-border text-left text-[10px] text-muted-foreground">
                        <th className="py-1 pr-2 font-sans">
                          {t("analysis.col_standard")}
                        </th>
                        <th className="py-1 px-2 text-right">NS</th>
                        <th className="py-1 px-2 text-right">EW</th>
                        <th className="py-1 px-2 text-right">UD</th>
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
                        digits={3}
                      />
                      <GmRow
                        label="CWA PGD (cm)"
                        peaks={a.cwa.max_disp}
                        vec={a.cwa.pgd_cm}
                        digits={3}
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
                        digits={3}
                      />
                      <GmRow
                        label="JMA PGD (cm)"
                        peaks={a.jma.max_disp}
                        vec={a.jma.pgd_cm}
                        digits={3}
                      />
                      {a.csis.available ? (
                        <>
                          <GmRow
                            label="CSIS PGA (m/s²)"
                            peaks={a.csis.max_acc_m_s2}
                            vec={a.csis.pga_m_s2}
                            digits={4}
                          />
                          <GmRow
                            label="CSIS PGV (m/s)"
                            peaks={a.csis.max_vel_m_s}
                            vec={a.csis.pgv_m_s}
                            digits={4}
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
                  <h3 className="mb-2 text-[12px] font-semibold">
                    {t("analysis.eng_table_title")}
                  </h3>
                  <div className="grid grid-cols-2 gap-x-4 gap-y-1.5 font-mono text-[11px]">
                    <Kv
                      k="Arias Intensity (Iₐ)"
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
                      k="RMS Acc (D₅₋₉₅)"
                      v={`${fmtNum(a.engineering.rms_acc_gal, 2)} gal`}
                    />
                    <Kv
                      k="Bracketed ≥ 5 gal"
                      v={`${a.engineering.bracketed_5gal_s.toFixed(2)} s`}
                    />
                    <Kv
                      k="Bracketed ≥ 0.05g"
                      v={`${a.engineering.bracketed_005g_s.toFixed(2)} s`}
                    />
                    <Kv
                      k="f_dom (NS/EW/UD)"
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
                  <h3 className="mb-2 text-[12px] font-semibold">
                    {t("analysis.duration_table_title")}
                  </h3>
                  <div className="grid grid-cols-5 gap-1 font-mono text-[10px]">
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
                              className="inline-flex h-4 min-w-5 items-center justify-center rounded px-1 text-[10px] font-bold"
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
                <h3 className="text-[12px] font-semibold">
                  {t("analysis.resp_table_title")}
                </h3>
                <span className="font-mono text-[10px] text-muted-foreground">
                  pre_filt = [{report.components[0]?.pre_filt.map((v) => v.toFixed(2)).join(", ")}] Hz · water_level = {report.components[0]?.water_level_db ?? 60} dB
                </span>
              </div>
              <div className="overflow-x-auto">
                <table className="w-full border-collapse font-mono text-[11px]">
                  <thead>
                    <tr className="border-b border-border text-left text-[10px] text-muted-foreground">
                      <th className="py-1 pr-2">Axis</th>
                      <th className="py-1 px-2">NSLC</th>
                      <th className="py-1 px-2 font-sans">
                        {t("analysis.resp_col_status")}
                      </th>
                      <th className="py-1 px-2 font-sans">
                        {t("analysis.resp_col_file")}
                      </th>
                      <th className="py-1 px-2 font-sans">
                        {t("analysis.resp_col_epoch")}
                      </th>
                      <th className="py-1 px-2">Units</th>
                      <th className="py-1 pl-2 text-right">Sensitivity</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border/50">
                    {report.components
                      .filter((c) => c.status !== "absent")
                      .map((c) => (
                        <tr key={c.axis}>
                          <td className="py-1 pr-2 font-semibold">{c.axis}</td>
                          <td className="py-1 px-2">{c.nslc}</td>
                          <td className="py-1 px-2">
                            <span
                              className={cn(
                                "rounded-[2px] px-1.5 py-0.5 text-[10px]",
                                c.calibrated
                                  ? "bg-emerald-500/15 text-emerald-400"
                                  : "bg-amber-500/15 text-amber-400"
                              )}
                            >
                              {c.status}
                            </span>
                          </td>
                          <td className="py-1 px-2 text-muted-foreground">
                            {c.source_file
                              ? `${c.source_file} (${c.format}, ${c.stage_count} stg)`
                              : "—"}
                          </td>
                          <td className="py-1 px-2 text-muted-foreground">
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
                          <td className="py-1 px-2">{c.input_units || "—"}</td>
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
          <div className="mx-auto mt-6 flex max-w-2xl flex-col gap-4 rounded-[6px] border-2 border-dashed border-amber-500/45 bg-panel/80 p-6">
            <div className="flex items-start gap-3">
              <AlertTriangleIcon className="mt-0.5 size-6 shrink-0 text-amber-400" />
              <div className="min-w-0 flex-1">
                <h2 className="text-[15px] font-semibold text-foreground">
                  {report.components.some((c) => c.status === "out_of_range")
                    ? t("analysis.out_of_range_title")
                    : t("analysis.missing_resp_title")}
                </h2>
                <p className="mt-1 text-[12px] text-muted-foreground">
                  {t("analysis.missing_resp_desc")}
                </p>
                <p className="mt-1 font-mono text-[11px] text-muted-foreground">
                  {t("analysis.waveform_time")}:{" "}
                  {localStamp(report.start_epoch, offsetSeconds)} ~{" "}
                  {localClock(report.end_epoch, offsetSeconds)} ({tzLabel})
                </p>
              </div>
            </div>

            <div className="rounded-[4px] border border-border bg-background/70 p-3 font-mono text-[11px]">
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
                        <span
                          className={cn(
                            "rounded-[2px] border px-1.5 py-px text-[10px]",
                            c.calibrated
                              ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-300"
                              : "border-amber-500/40 bg-amber-500/10 text-amber-300"
                          )}
                        >
                          {c.status}
                        </span>
                      </div>
                      {c.note ? (
                        <span className="font-sans text-[11px] text-muted-foreground">
                          {c.note}
                        </span>
                      ) : null}
                      {c.available_epochs.length > 0 ? (
                        <div className="mt-0.5 text-[10px] text-amber-300/90">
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
              <p className="text-[12px] font-medium text-foreground">
                {t("analysis.missing_resp_drop")}
              </p>
              <div className="flex flex-wrap items-center justify-center gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="default"
                  className="gap-1.5"
                  onClick={() => void handlePickImportFiles()}
                >
                  <UploadIcon className="size-3.5" />
                  {t("responses.import")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  className="gap-1.5"
                  onClick={() => void handlePickImportFolders()}
                >
                  <FolderInputIcon className="size-3.5" />
                  {t("responses.import_folder")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  className="gap-1.5"
                  onClick={() =>
                    void engine.openResponsesDir().catch(() => undefined)
                  }
                >
                  <FolderOpenIcon className="size-3.5" />
                  {t("responses.open_dir")}
                </Button>
              </div>
              {respSummary?.db_path ? (
                <p className="font-mono text-[10px] break-all text-muted-foreground">
                  {respSummary.db_path}
                </p>
              ) : null}
            </div>

            <p className="text-center text-[11px] text-muted-foreground">
              {t("analysis.missing_resp_gdms_hint")}
            </p>
          </div>
        ) : null}
      </main>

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
        <div className="truncate text-[10px] font-medium text-muted-foreground">
          {title}
        </div>
        <div className="truncate font-mono text-[15px] font-semibold">
          {primary}
        </div>
        <div className="truncate font-mono text-[10px] text-muted-foreground">
          {sub}
        </div>
      </div>
    </div>
  )
}

function GmRow({
  label,
  peaks,
  vec,
  digits = 2,
}: {
  label: string
  peaks: { ns: number; ew: number; ud: number }
  vec: number
  digits?: number
}) {
  return (
    <tr>
      <td className="py-1 pr-2 font-sans text-muted-foreground">{label}</td>
      <td className="py-1 px-2 text-right">{fmtNum(peaks.ns, digits)}</td>
      <td className="py-1 px-2 text-right">{fmtNum(peaks.ew, digits)}</td>
      <td className="py-1 px-2 text-right">{fmtNum(peaks.ud, digits)}</td>
      <td className="py-1 pl-2 text-right font-semibold text-foreground">
        {fmtNum(vec, digits)}
      </td>
    </tr>
  )
}

function Kv({ k, v }: { k: string; v: string }) {
  return (
    <div className="flex flex-col border-b border-border/40 pb-1">
      <span className="font-sans text-[10px] text-muted-foreground">{k}</span>
      <span className="truncate text-foreground">{v}</span>
    </div>
  )
}
