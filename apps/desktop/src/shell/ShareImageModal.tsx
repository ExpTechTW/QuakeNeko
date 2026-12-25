import { useEffect, useRef, useState } from "react"
import { CheckIcon, CopyIcon, DownloadIcon } from "lucide-react"

import { useTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Dialog } from "@/components/ui/dialog.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { ReportTheme } from "@/engine/client.ts"
import { useActions, useLocale } from "@/state/provider.tsx"
import { cn } from "cn"
import { ShareHeader, useSharePng } from "./sharePng.tsx"

/** The image starts light only when the app is set to light; else dark. */
function resolveInitialReportTheme(
  appTheme: "dark" | "light" | "system"
): ReportTheme {
  return appTheme === "light" ? "light" : "dark"
}

interface ShareImageModalProps {
  /** The dialog's `data-modal`. */
  kind: string
  title: string
  /** The footer's line until an action reports. */
  hint: string
  /** Shown over the preview while the engine draws. */
  rendering: string
  copiedNotice: string
  savedNotice: string
  /** False while the image's inputs are not there yet: it waits, drawing nothing. */
  ready?: boolean
  /** Changes whenever the image must be drawn again. */
  drawKey: string
  /** The engine's PNG (base64) in `theme`, times in the display zone. */
  render: (theme: ReportTheme, tzOffsetSecs: number) => Promise<string>
  /** Saves the image through the engine's dialog; the path, or null when cancelled. */
  save: (theme: ReportTheme, tzOffsetSecs: number) => Promise<string | null>
}

/**
 * The share dialog of an image the engine draws headless in Rust (the
 * location report, the 震度 map): toggle Dark / Light, inspect the
 * 1920×1080 PNG, copy it straight to the clipboard, or save it through the
 * native dialog.
 */
export function ShareImageModal({
  kind,
  title,
  hint,
  rendering,
  copiedNotice,
  savedNotice,
  ready = true,
  drawKey,
  render,
  save,
}: ShareImageModalProps) {
  const { t } = useLocale()
  const actions = useActions()
  const { theme: appTheme } = useTheme()
  const { offsetSeconds } = useTimeZone()
  // The draw follows `drawKey`, not each render's new closure.
  const renderRef = useRef(render)
  renderRef.current = render

  const [reportTheme, setReportTheme] = useState<ReportTheme>(() =>
    resolveInitialReportTheme(appTheme)
  )
  const [pngBase64, setPngBase64] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const {
    copied,
    saving,
    status,
    setStatus,
    copy,
    save: write,
  } = useSharePng(t, copiedNotice, savedNotice)

  useEffect(() => {
    let active = true
    setLoading(true)
    setError(null)
    setStatus(null)
    if (!ready) {
      return () => {
        active = false
      }
    }
    void renderRef
      .current(reportTheme, offsetSeconds)
      .then((b64) => {
        if (!active) {
          return
        }
        setPngBase64(b64)
        setLoading(false)
      })
      .catch((err: unknown) => {
        if (!active) {
          return
        }
        setPngBase64(null)
        setError(err instanceof Error ? err.message : String(err))
        setLoading(false)
      })
    return () => {
      active = false
    }
  }, [reportTheme, offsetSeconds, ready, drawKey, setStatus])

  return (
    <Dialog
      onOpenChange={(open) => {
        if (!open) {
          actions.closeModal()
        }
      }}
      size="lg"
      data-modal={kind}
      className="flex flex-col p-0 text-xs"
    >
      <ShareHeader
        t={t}
        title={title}
        size="1920 × 1080"
        theme={reportTheme}
        themeAttr="data-share-theme"
        onTheme={setReportTheme}
      />

      {/* 16:9 Live Preview */}
      <div className="p-3.5">
        <div className="relative aspect-video w-full overflow-hidden rounded border bg-background/80">
          {pngBase64 ? (
            <img
              data-share-preview
              src={`data:image/png;base64,${pngBase64}`}
              alt={title}
              className={cn(
                "size-full object-contain transition-opacity duration-150",
                loading ? "opacity-50" : "opacity-100"
              )}
            />
          ) : null}
          {loading ? (
            <div className="absolute inset-0 flex items-center justify-center gap-2 bg-background/40 text-muted-foreground">
              <Spinner className="size-4" />
              <span>{rendering}</span>
            </div>
          ) : null}
          {error && !loading ? (
            <div className="absolute inset-0 flex items-center justify-center px-6 text-center text-destructive">
              {error}
            </div>
          ) : null}
        </div>
      </div>

      {/* Footer actions */}
      <div className="flex items-center justify-between gap-3 border-t px-3.5 py-2.5">
        <span
          data-share-status
          className="min-w-0 truncate text-ui-sm text-muted-foreground"
        >
          {status ?? hint}
        </span>
        <div className="flex shrink-0 items-center gap-2">
          <Button
            data-ui="control"
            data-share-copy
            size="sm"
            variant="outline"
            disabled={loading || !pngBase64}
            onClick={() => void copy(pngBase64 ?? "")}
          >
            {copied ? (
              <CheckIcon className="size-3.5 text-ok" />
            ) : (
              <CopyIcon className="size-3.5" />
            )}
            <span>{copied ? t("share.copied") : t("share.copy")}</span>
          </Button>
          <Button
            data-ui="control"
            data-share-save
            size="sm"
            disabled={loading || saving || !pngBase64}
            onClick={() => void write(() => save(reportTheme, offsetSeconds))}
          >
            {saving ? (
              <Spinner className="size-3.5" />
            ) : (
              <DownloadIcon className="size-3.5" />
            )}
            <span>{t("share.save")}</span>
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
