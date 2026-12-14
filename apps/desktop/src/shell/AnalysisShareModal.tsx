import { useEffect, useRef, useState } from "react"
import { Dialog } from "@base-ui/react/dialog"
import {
  CheckIcon,
  CopyIcon,
  DownloadIcon,
  MoonIcon,
  SunIcon,
} from "lucide-react"

import { useTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type {
  ChannelAnalysisReport,
  EngineClient,
  GroundMotionAnalysis,
  ReportTheme,
} from "@/engine/client.ts"
import type { Locale } from "@/i18n/index.ts"
import { translate } from "@/i18n/index.ts"
import { cn } from "cn"
import {
  ANALYSIS_SHARE_HEIGHT,
  ANALYSIS_SHARE_WIDTH,
  buildAnalysisShareFileName,
  renderAnalysisSharePng,
} from "./analysisShareImage.ts"

function resolveInitialTheme(
  appTheme: "dark" | "light" | "system"
): ReportTheme {
  if (appTheme === "dark" || appTheme === "light") {
    return appTheme
  }
  if (
    typeof document !== "undefined" &&
    document.documentElement.classList.contains("dark")
  ) {
    return "dark"
  }
  return "dark"
}

function base64ToPngBlob(b64: string): Blob {
  const bin = atob(b64)
  const bytes = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i += 1) {
    bytes[i] = bin.charCodeAt(i)
  }
  return new Blob([bytes], { type: "image/png" })
}

/**
 * Preview & export dialog for the 2400×1760 detailed ground-motion &
 * multi-country seismic intensity share PNG.
 */
export function AnalysisShareModal({
  engine,
  report,
  analysis,
  locale,
  onClose,
}: {
  engine: EngineClient
  report: ChannelAnalysisReport
  analysis: GroundMotionAnalysis
  locale: Locale
  onClose: () => void
}) {
  const t = (key: string) => translate(locale, key)
  const { theme: appTheme } = useTheme()
  const { zone, offsetSeconds } = useTimeZone()
  const tzLabel = zone === "utc" ? "UTC" : "UTC+8"

  const [reportTheme, setReportTheme] = useState<ReportTheme>(() =>
    resolveInitialTheme(appTheme)
  )
  const [pngBase64, setPngBase64] = useState<string | null>(null)
  const [rendering, setRendering] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const [saving, setSaving] = useState(false)
  const [status, setStatus] = useState<string | null>(null)
  const copyTimer = useRef(0)

  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

  useEffect(() => {
    setRendering(true)
    setError(null)
    setStatus(null)
    const id = window.requestAnimationFrame(() => {
      try {
        const b64 = renderAnalysisSharePng({
          report,
          analysis,
          theme: reportTheme,
          locale,
          offsetSeconds,
          tzLabel,
        })
        setPngBase64(b64)
      } catch (err: unknown) {
        setPngBase64(null)
        setError(err instanceof Error ? err.message : String(err))
      } finally {
        setRendering(false)
      }
    })
    return () => window.cancelAnimationFrame(id)
  }, [report, analysis, reportTheme, locale, offsetSeconds, tzLabel])

  const copyImage = async () => {
    if (!pngBase64) {
      return
    }
    try {
      const blob = base64ToPngBlob(pngBase64)
      if (
        typeof ClipboardItem !== "undefined" &&
        navigator.clipboard &&
        typeof navigator.clipboard.write === "function"
      ) {
        await navigator.clipboard.write([
          new ClipboardItem({ "image/png": blob }),
        ])
        setCopied(true)
        setStatus(t("analysis.share_copied"))
        window.clearTimeout(copyTimer.current)
        copyTimer.current = window.setTimeout(() => setCopied(false), 1800)
      } else {
        setStatus(t("share.copy_unsupported"))
      }
    } catch (err) {
      setStatus(err instanceof Error ? err.message : t("share.copy_failed"))
    }
  }

  const saveImage = async () => {
    if (!pngBase64) {
      return
    }
    setSaving(true)
    setStatus(null)
    try {
      const defaultName = buildAnalysisShareFileName(
        report,
        reportTheme,
        offsetSeconds
      )
      const saved = await engine.savePngBytes(pngBase64, defaultName)
      if (saved) {
        setStatus(t("share.saved_notice"))
      }
    } catch (err) {
      setStatus(err instanceof Error ? err.message : String(err))
    } finally {
      setSaving(false)
    }
  }

  return (
    <Dialog.Root
      open
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/65 backdrop-blur-[2px]" />
        <Dialog.Popup
          data-modal="share_analysis"
          className="fixed top-1/2 left-1/2 z-50 flex max-h-[92vh] w-[min(94vw,1040px)] -translate-x-1/2 -translate-y-1/2 flex-col rounded-md border bg-panel text-xs shadow-2xl outline-none"
        >
          {/* Header */}
          <div className="flex items-center justify-between gap-2 border-b px-3.5 py-2.5">
            <div className="flex items-center gap-2">
              <Dialog.Title className="text-[13px] font-semibold">
                {t("analysis.share_title")}
              </Dialog.Title>
              <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                {ANALYSIS_SHARE_WIDTH} × {ANALYSIS_SHARE_HEIGHT} PNG
              </span>
            </div>
            <div className="flex items-center gap-2">
              <div
                role="radiogroup"
                aria-label={t("share.theme")}
                className="inline-flex items-center rounded border bg-background p-0.5"
              >
                {(
                  [
                    {
                      id: "dark",
                      label: t("share.theme_dark"),
                      Icon: MoonIcon,
                    },
                    {
                      id: "light",
                      label: t("share.theme_light"),
                      Icon: SunIcon,
                    },
                  ] as const
                ).map(({ id, label, Icon }) => {
                  const selected = reportTheme === id
                  return (
                    <button
                      key={id}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      data-analysis-share-theme={id}
                      onClick={() => setReportTheme(id)}
                      className={cn(
                        "inline-flex h-6 items-center gap-1 rounded-[3px] px-2 text-[11px] font-medium transition-colors",
                        selected
                          ? "bg-[var(--accent)] text-black"
                          : "text-muted-foreground hover:text-foreground"
                      )}
                    >
                      <Icon className="size-3" />
                      {label}
                    </button>
                  )
                })}
              </div>
              <Dialog.Close
                data-ui="control"
                className="rounded px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-raised hover:text-foreground"
              >
                {t("action.close")}
              </Dialog.Close>
            </div>
          </div>

          {/* Preview */}
          <div className="min-h-0 flex-1 overflow-auto p-3.5">
            <div
              className="relative mx-auto w-full overflow-hidden rounded border bg-background/80"
              style={{
                aspectRatio: `${ANALYSIS_SHARE_WIDTH} / ${ANALYSIS_SHARE_HEIGHT}`,
              }}
            >
              {pngBase64 ? (
                <img
                  data-analysis-share-preview
                  src={`data:image/png;base64,${pngBase64}`}
                  alt={t("analysis.share_title")}
                  className={cn(
                    "size-full object-contain transition-opacity duration-150",
                    rendering ? "opacity-45" : "opacity-100"
                  )}
                />
              ) : null}
              {rendering ? (
                <div className="absolute inset-0 flex items-center justify-center gap-2 bg-background/40 text-muted-foreground">
                  <Spinner className="size-4" />
                  <span>{t("share.rendering")}</span>
                </div>
              ) : error ? (
                <div className="absolute inset-0 flex items-center justify-center p-4 text-center text-danger">
                  {error}
                </div>
              ) : null}
            </div>
          </div>

          {/* Footer actions */}
          <div className="flex items-center justify-between gap-2 border-t px-3.5 py-2.5">
            <span className="min-w-0 truncate text-[11px] text-muted-foreground">
              {status ?? ""}
            </span>
            <div className="flex shrink-0 items-center gap-2">
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={!pngBase64 || rendering}
                onClick={() => void copyImage()}
                className="gap-1.5"
              >
                {copied ? (
                  <CheckIcon className="size-3.5 text-emerald-400" />
                ) : (
                  <CopyIcon className="size-3.5" />
                )}
                {copied ? t("share.copied") : t("share.copy")}
              </Button>
              <Button
                type="button"
                size="xs"
                variant="default"
                disabled={!pngBase64 || rendering || saving}
                onClick={() => void saveImage()}
                className="gap-1.5"
              >
                <DownloadIcon className="size-3.5" />
                {t("share.save")}
              </Button>
            </div>
          </div>
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
