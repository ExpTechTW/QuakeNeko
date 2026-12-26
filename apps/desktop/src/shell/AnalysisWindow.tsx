import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react"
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
import { scaleNeedsRing, type ScaleStyle } from "@/lib/intensityScale.ts"
import { token } from "@/lib/tokens.ts"
import {
  attachConfigMirror,
  useGeneral,
  useResponsesSummary,
} from "@/state/config.ts"
import { noticeHub } from "@/state/hub.ts"
import { routeAnalysisDrop } from "@/state/responseDrops.ts"
import { cn } from "cn"
import { AnalysisChart, CHART_HEIGHT_PX } from "./AnalysisCharts.tsx"
import { AnalysisShareModal } from "./AnalysisShareModal.tsx"
import {
  analysisIdent,
  buildAnalysisView,
  DEFAULT_ANALYSIS_UI,
  type AnalysisUiState,
  type AnalysisView,
  type IntensityCardView,
  type Tone,
} from "./analysisView.ts"
import { ResponseImportDialog } from "./ResponseImportModal.tsx"
import { ResponsesSettingsSection } from "./ResponsesSettings.tsx"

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
  // The engine's `general`: a language chosen in any window shows here too.
  const { locale } = useGeneral()
  const t = useCallback((key: string) => translate(locale, key), [locale])
  const { offsetSeconds } = useTimeZone()
  const dark = useResolvedTheme() === "dark"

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
  // The window's view choices: the share image follows them (one view model).
  const [ui, setUi] = useState<AnalysisUiState>(DEFAULT_ANALYSIS_UI)

  // The window's notices come through the webview's hub, which keeps the
  // settings mirror current: the responses summary is read from it, so an
  // import or delete in any window shows here (docs/STATE.md, "Responses").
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
          void getCurrentWindow()
            .setTitle(
              `QuakeNeko — ${analysisIdent(rep)} ${t("analysis.window_title")}`
            )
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

  const tzLabel = zoneLabel(offsetSeconds)
  // What the window and its share image show: one model, built from the
  // engine's analysis and the window's choices (`analysisView.ts`).
  const view = useMemo<AnalysisView | null>(
    () =>
      report?.analysis
        ? buildAnalysisView(report, report.analysis, ui, { t, offsetSeconds })
        : null,
    [report, ui, t, offsetSeconds]
  )
  const patchUi = useCallback(
    (patch: Partial<AnalysisUiState>) =>
      setUi((prev) => ({ ...prev, ...patch })),
    []
  )

  return (
    <div className="relative flex h-svh flex-col overflow-hidden bg-background text-ui text-foreground">
      {/* Top toolbar */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-border bg-panel px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <ActivityIcon className="size-4 shrink-0 text-accent" />
          <span className="font-mono text-ui-lg font-semibold">
            {view ? view.header.ident : report ? analysisIdent(report) : nslc}
          </span>
          {report?.station_name ? (
            <span className="truncate text-muted-foreground">
              {report.station_name}
            </span>
          ) : null}
          {view ? (
            <>
              {view.header.coords ? (
                <span className="shrink-0 font-mono text-ui-sm text-muted-foreground">
                  {view.header.coords}
                </span>
              ) : null}
              <span
                className={cn(
                  "rounded-[2px] px-1.5 py-0.5 text-micro font-medium",
                  toneBadge(view.header.components.tone)
                )}
              >
                {view.header.components.label}
              </span>
              <span className="font-mono text-ui-sm text-muted-foreground">
                {view.header.sampling}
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
            disabled={loading || !view}
            className="h-[calc(var(--control-h)+6px)] gap-1 px-2 text-ui-sm"
            data-analysis-share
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
        ) : view ? (
          <AnalysisReportBody
            view={view}
            dark={dark}
            onUi={patchUi}
            bannerExtra={
              respSummary ? (
                <span className="shrink-0 font-mono text-micro text-muted-foreground">
                  {fill(t("responses.inventory_badge"), {
                    stations: String(respSummary.station_count),
                    epochs: String(respSummary.epoch_count),
                  })}
                  {respSummary.temporary_epoch_count > 0 ? (
                    <span
                      data-analysis-temporary-counts
                      className="text-accent"
                    >
                      {" · "}
                      {fill(t("responses.temporary_counts"), {
                        epochs: String(respSummary.temporary_epoch_count),
                      })}
                    </span>
                  ) : null}
                </span>
              ) : null
            }
          />
        ) : report ? (
          <div className="mx-auto mt-6 flex max-w-2xl flex-col gap-4 rounded-[6px] border-2 border-dashed border-warn/45 bg-panel/80 p-6">
            <div className="flex items-start gap-3">
              <AlertTriangleIcon className="mt-0.5 size-6 shrink-0 text-warn" />
              <div className="min-w-0 flex-1">
                <h2 className="text-ui-lg font-semibold text-foreground">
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

      {shareOpen && view ? (
        <AnalysisShareModal
          engine={engine}
          view={view}
          initialTheme={dark ? "dark" : "light"}
          t={t}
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

/** A status badge's border and fill for its tone. */
function toneBadge(tone: Tone): string {
  return tone === "ok"
    ? "border border-ok/50 bg-ok/10 text-foreground"
    : "border border-warn/50 bg-warn/10 text-foreground"
}

/** A tab or mode button in a small segmented group. */
function segmentClass(active: boolean): string {
  return cn(
    "h-[calc(var(--control-h)-2px)] rounded-[2px] px-2",
    active ? "bg-raised font-medium text-foreground" : "text-muted-foreground"
  )
}

/**
 * A scale level in its colour (`lib/intensityScale.ts`); neutral without
 * one. On `surface` (the colour it sits on), a class colour below 3:1 gets
 * the 1.5 px `--foreground` ring at 60 % (docs/CHARTS.md section 1.3).
 */
function ScaleBadge({
  style,
  surface,
  className,
  children,
}: {
  style: ScaleStyle | null
  surface: string
  className: string
  children: ReactNode
}) {
  const ring = style !== null && scaleNeedsRing(style.bg, surface)
  return (
    <span
      data-scale-ring={ring ? "" : undefined}
      className={cn(
        className,
        style ? null : "bg-raised text-foreground",
        ring ? "ring-[1.5px] ring-foreground/60" : null
      )}
      style={style ? { backgroundColor: style.bg, color: style.fg } : undefined}
    >
      {children}
    </span>
  )
}

/** The colours a scale badge can sit on, for its ring. */
interface BadgeSurfaces {
  /** A card or panel (`--panel`). */
  panel: string
  /** A cell inside a panel (`--background` under its tint). */
  cell: string
}

/**
 * The analysis as the window shows it, every value, label, colour and
 * panel from `view` (`buildAnalysisView`), the model the share image draws
 * too. `bannerExtra` is the window's own line in the status banner (the
 * response library's counts), not part of the analysis.
 */
export function AnalysisReportBody({
  view,
  dark,
  onUi,
  bannerExtra,
}: {
  view: AnalysisView
  dark: boolean
  onUi: (patch: Partial<AnalysisUiState>) => void
  bannerExtra?: ReactNode
}) {
  const { header } = view
  const theme = dark ? "dark" : "light"
  const surfaces: BadgeSurfaces = {
    panel: token(theme, "--panel"),
    cell: token(theme, "--background"),
  }
  return (
    <div className="mx-auto flex max-w-[1600px] flex-col gap-3">
      {/* Calibration status / warnings banner */}
      <div
        data-analysis-banner
        className={cn(
          "flex flex-wrap items-center justify-between gap-2 rounded-[4px] border px-3 py-2 text-ui-sm",
          header.status.tone === "ok"
            ? "border-ok/40 bg-ok/10"
            : "border-warn/40 bg-warn/10"
        )}
      >
        <div className="flex min-w-0 items-center gap-2">
          {header.status.tone === "ok" ? (
            <CheckCircle2Icon className="size-4 shrink-0 text-ok" />
          ) : (
            <AlertTriangleIcon className="size-4 shrink-0 text-warn" />
          )}
          <div className="min-w-0">
            <span className="font-medium">{header.status.label}</span>
            <span className="ml-2 font-mono text-micro text-muted-foreground">
              {header.span}
            </span>
            {header.warnings.length > 0 ? (
              <p className="mt-0.5 text-ui-sm text-warn">
                {header.warnings.join(" · ")}
              </p>
            ) : null}
          </div>
        </div>
        {bannerExtra}
      </div>

      {/* Intensity scale cards */}
      <section
        data-analysis-cards
        className="grid grid-cols-2 gap-2 md:grid-cols-3 xl:grid-cols-6"
      >
        {view.cards.map((card) => (
          <IntensityCard key={card.id} card={card} surface={surfaces.panel} />
        ))}
      </section>

      <section className="grid grid-cols-1 gap-3 lg:grid-cols-12">
        {/* Left: acceleration / velocity / displacement, PGA, PGV, JMA realtime */}
        <div className="flex flex-col gap-2 rounded-[4px] border border-border bg-panel p-2.5 lg:col-span-7">
          {view.waveforms.map((panel) => (
            <AnalysisChart
              key={panel.id}
              panel={panel}
              dark={dark}
              height={CHART_HEIGHT_PX.triaxial}
            />
          ))}
          {view.amplitudes.map((panel) => (
            <AnalysisChart
              key={panel.id}
              panel={panel}
              dark={dark}
              height={CHART_HEIGHT_PX.amplitude}
            />
          ))}
        </div>

        {/* Right: Fourier, response spectra, engineering panel */}
        <div className="flex flex-col gap-3 lg:col-span-5">
          <div className="rounded-[4px] border border-border bg-panel p-2.5">
            <AnalysisChart
              panel={view.fourier}
              dark={dark}
              height={CHART_HEIGHT_PX.fourier}
            />
          </div>

          <div className="rounded-[4px] border border-border bg-panel p-2.5">
            <div className="mb-1.5 flex items-center justify-between">
              <span className="text-ui-sm font-medium text-muted-foreground">
                {view.response.heading}
              </span>
              <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-micro">
                {view.response.options.map((option) => (
                  <button
                    key={option.id}
                    type="button"
                    tabIndex={0}
                    aria-pressed={view.response.mode === option.id}
                    data-analysis-spectrum={option.id}
                    className={segmentClass(view.response.mode === option.id)}
                    onClick={() => onUi({ spectrum: option.id })}
                  >
                    {option.label}
                  </button>
                ))}
              </div>
            </div>
            <AnalysisChart
              panel={view.response.panel}
              dark={dark}
              height={CHART_HEIGHT_PX.response}
            />
          </div>

          <div className="rounded-[4px] border border-border bg-panel p-2.5">
            <div className="mb-2 flex items-center justify-between gap-2">
              <div className="inline-flex rounded-[3px] border border-border bg-background p-0.5 text-micro">
                {view.engineering.tabs.map((tab) => (
                  <button
                    key={tab.id}
                    type="button"
                    tabIndex={0}
                    aria-pressed={view.engineering.tab === tab.id}
                    data-analysis-engineering={tab.id}
                    className={segmentClass(view.engineering.tab === tab.id)}
                    onClick={() => onUi({ engineering: tab.id })}
                  >
                    {tab.label}
                  </button>
                ))}
              </div>
            </div>
            <AnalysisChart
              panel={view.engineering.panel}
              dark={dark}
              height={CHART_HEIGHT_PX.engineering}
            />
            {view.engineering.lpgmBands ? (
              <div className="mt-2 grid grid-cols-7 gap-1 text-center font-mono text-micro">
                {view.engineering.lpgmBands.map((band) => (
                  <div
                    key={band.label}
                    className="rounded-[3px] border border-border/70 bg-background/60 p-1"
                  >
                    <div className="text-micro text-muted-foreground">
                      {band.label}
                    </div>
                    <ScaleBadge
                      style={band.style}
                      surface={surfaces.cell}
                      className="mx-auto my-0.5 inline-flex h-5 w-5 items-center justify-center rounded text-ui-sm font-bold"
                    >
                      {band.cls}
                    </ScaleBadge>
                    <div className="text-micro text-muted-foreground">
                      {band.value}
                    </div>
                  </div>
                ))}
              </div>
            ) : null}
          </div>
        </div>
      </section>

      {/* Peaks, engineering metrics, tier durations */}
      <section className="grid grid-cols-1 gap-3 xl:grid-cols-12">
        <div className="rounded-[4px] border border-border bg-panel p-3 xl:col-span-7">
          <h3 className="mb-2 text-ui font-semibold">{view.peaks.title}</h3>
          <div className="overflow-x-auto">
            <table
              data-analysis-peaks
              className="w-full border-collapse font-mono text-ui-sm"
            >
              <thead>
                <tr className="border-b border-border text-left text-micro text-muted-foreground">
                  {view.peaks.columns.map((column, i) => (
                    <th
                      key={column}
                      className={
                        i === 0
                          ? "py-1 pr-2 font-sans"
                          : i === 4
                            ? "py-1 pl-2 text-right font-sans"
                            : "px-2 py-1 text-right"
                      }
                    >
                      {column}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody className="divide-y divide-border/50">
                {view.peaks.rows.map((row) => (
                  <tr key={row.label}>
                    <td className="py-1 pr-2 font-sans text-muted-foreground">
                      {row.label}
                    </td>
                    {row.values.map((value, i) => (
                      <td
                        key={i}
                        className={
                          i === 3
                            ? "py-1 pl-2 text-right font-semibold text-foreground"
                            : "px-2 py-1 text-right"
                        }
                      >
                        {value}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>

        <div className="flex flex-col gap-3 xl:col-span-5">
          <div className="rounded-[4px] border border-border bg-panel p-3">
            <h3 className="mb-2 text-ui font-semibold">{view.metrics.title}</h3>
            <div className="grid grid-cols-2 gap-x-4 gap-y-1.5 font-mono text-ui-sm">
              {view.metrics.items.map((item) => (
                <Kv key={item.key} k={item.key} v={item.value} />
              ))}
            </div>
          </div>

          <div className="rounded-[4px] border border-border bg-panel p-3">
            <h3 className="mb-2 text-ui font-semibold">
              {view.durations.title}
            </h3>
            <div className="grid grid-cols-5 gap-1 font-mono text-micro">
              {view.durations.items.map((d) => (
                <div
                  key={d.level}
                  className="rounded-[3px] border border-border/60 bg-background/50 p-1.5"
                >
                  <div className="flex items-center justify-between">
                    <ScaleBadge
                      style={d.style}
                      surface={surfaces.cell}
                      className="inline-flex h-4 min-w-5 items-center justify-center rounded px-1 text-micro font-bold"
                    >
                      {d.level}
                    </ScaleBadge>
                  </div>
                  <div className="mt-1 text-muted-foreground">{d.cwa}</div>
                  <div className="text-muted-foreground">{d.jma}</div>
                </div>
              ))}
            </div>
          </div>
        </div>
      </section>

      {/* Response & epoch audit */}
      <section
        data-analysis-responses
        className="rounded-[4px] border border-border bg-panel p-3"
      >
        <div className="mb-2 flex items-center justify-between">
          <h3 className="text-ui font-semibold">{view.responses.title}</h3>
          {view.responses.deconv ? (
            <span className="font-mono text-micro text-muted-foreground">
              {view.responses.deconv}
            </span>
          ) : null}
        </div>
        <div className="overflow-x-auto">
          <table className="w-full border-collapse font-mono text-ui-sm">
            <thead>
              <tr className="border-b border-border text-left text-micro text-muted-foreground">
                {view.responses.columns.map((column, i) => (
                  <th
                    key={column}
                    className={
                      i === 0
                        ? "py-1 pr-2 font-sans"
                        : i === 1
                          ? "px-2 py-1"
                          : i === 6
                            ? "py-1 pl-2 text-right font-sans"
                            : "px-2 py-1 font-sans"
                    }
                  >
                    {column}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-border/50">
              {view.responses.rows.map((row) => (
                <tr key={row.axis}>
                  <td className="py-1 pr-2 font-semibold">{row.axis}</td>
                  <td className="px-2 py-1">{row.nslc}</td>
                  <td className="px-2 py-1">
                    <span className="inline-flex items-center gap-1">
                      <span
                        className={cn(
                          "rounded-[2px] px-1.5 py-0.5 text-micro",
                          toneBadge(row.tone)
                        )}
                      >
                        {row.status}
                      </span>
                      {row.temporary ? (
                        <span className="rounded-[2px] border border-accent/50 bg-accent/10 px-1.5 py-0.5 font-sans text-micro text-foreground">
                          {row.temporary}
                        </span>
                      ) : null}
                    </span>
                  </td>
                  <td className="px-2 py-1 text-muted-foreground">
                    {row.file}
                  </td>
                  <td className="px-2 py-1 text-muted-foreground">
                    {row.epoch}
                  </td>
                  <td className="px-2 py-1">{row.units}</td>
                  <td className="py-1 pl-2 text-right">{row.sensitivity}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </div>
  )
}

function IntensityCard({
  card,
  surface,
}: {
  card: IntensityCardView
  surface: string
}) {
  return (
    <div
      data-analysis-card={card.id}
      className="flex items-center gap-2.5 rounded-[4px] border border-border bg-panel p-2.5"
    >
      <ScaleBadge
        style={card.style}
        surface={surface}
        className="flex size-[calc(var(--control-h)+14px)] shrink-0 items-center justify-center rounded-[4px] font-mono text-ui-lg font-bold"
      >
        {card.badge}
      </ScaleBadge>
      <div className="min-w-0 flex-1">
        <div className="truncate text-micro font-medium text-muted-foreground">
          {card.title}
        </div>
        <div className="truncate font-mono text-ui-lg font-semibold">
          {card.primary}
        </div>
        <div className="truncate font-mono text-micro text-muted-foreground">
          {card.sub}
        </div>
      </div>
    </div>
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
