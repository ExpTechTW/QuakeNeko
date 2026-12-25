import { useEffect, useState } from "react"
import { CheckIcon, CopyIcon, DownloadIcon } from "lucide-react"

import { Button } from "@/components/ui/button.tsx"
import { Dialog } from "@/components/ui/dialog.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { EngineClient, ReportTheme } from "@/engine/client.ts"
import { cn } from "cn"
import {
  ANALYSIS_SHARE_HEIGHT,
  ANALYSIS_SHARE_WIDTH,
  buildAnalysisShareFileName,
  renderAnalysisSharePng,
} from "./analysisShareImage.ts"
import type { AnalysisView } from "./analysisView.ts"
import { ShareHeader, useSharePng } from "./sharePng.tsx"

/**
 * Preview & export dialog for the 2400×1760 detailed ground-motion &
 * multi-country seismic intensity share PNG. The picture is drawn from
 * `view`, the very model the analysis window shows (its language, zone,
 * response spectrum and engineering tab), so it changes with the window.
 * Only the picture's theme is chosen here, starting at the window's.
 */
export function AnalysisShareModal({
  engine,
  view,
  initialTheme,
  t,
  onClose,
}: {
  engine: EngineClient
  view: AnalysisView
  initialTheme: ReportTheme
  t: (key: string) => string
  onClose: () => void
}) {
  const [reportTheme, setReportTheme] = useState<ReportTheme>(initialTheme)
  const [pngBase64, setPngBase64] = useState<string | null>(null)
  const [rendering, setRendering] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const { copied, saving, status, setStatus, copy, save } = useSharePng(
    t,
    t("analysis.share_copied"),
    t("share.saved_notice")
  )

  useEffect(() => {
    setRendering(true)
    setError(null)
    setStatus(null)
    const id = window.requestAnimationFrame(() => {
      try {
        const b64 = renderAnalysisSharePng({ view, theme: reportTheme })
        setPngBase64(b64)
      } catch (err: unknown) {
        setPngBase64(null)
        setError(err instanceof Error ? err.message : String(err))
      } finally {
        setRendering(false)
      }
    })
    return () => window.cancelAnimationFrame(id)
  }, [view, reportTheme, setStatus])

  return (
    <Dialog
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
      size="full"
      data-modal="share_analysis"
      className="flex max-h-[92vh] flex-col p-0 text-xs"
    >
      <ShareHeader
        t={t}
        title={t("analysis.share_title")}
        size={`${ANALYSIS_SHARE_WIDTH} × ${ANALYSIS_SHARE_HEIGHT}`}
        theme={reportTheme}
        themeAttr="data-analysis-share-theme"
        onTheme={setReportTheme}
      />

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
        <span className="min-w-0 truncate text-ui-sm text-muted-foreground">
          {status ?? ""}
        </span>
        <div className="flex shrink-0 items-center gap-2">
          <Button
            type="button"
            size="xs"
            variant="outline"
            disabled={!pngBase64 || rendering}
            onClick={() => void copy(pngBase64 ?? "")}
            className="gap-1.5"
          >
            {copied ? (
              <CheckIcon className="size-3.5 text-ok" />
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
            onClick={() =>
              void save(() =>
                engine.savePngBytes(
                  pngBase64 ?? "",
                  buildAnalysisShareFileName(view, reportTheme)
                )
              )
            }
            className="gap-1.5"
          >
            <DownloadIcon className="size-3.5" />
            {t("share.save")}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
