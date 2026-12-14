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
import type { EventView, ReportTheme } from "@/engine/client.ts"
import { originTime, preferredMagnitude } from "@/event/format.ts"
import {
  useActions,
  useEngine,
  useLocale,
  useSessionSelector,
} from "@/state/provider.tsx"
import { cn } from "cn"

function resolveInitialReportTheme(appTheme: "dark" | "light" | "system"): ReportTheme {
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

function buildDefaultFileName(
  event: EventView | null,
  theme: ReportTheme,
  offsetSeconds: number
): string {
  const origin = event?.origin
  const parts = ["QuakeNeko"]
  if (origin && origin.time !== null && Number.isFinite(origin.time)) {
    const stamp = originTime(origin.time, offsetSeconds)
      .slice(0, 19)
      .replaceAll("-", "")
      .replaceAll(":", "")
      .replace(" ", "_")
    if (/^\d{8}_\d{6}$/.test(stamp)) {
      parts.push(stamp)
    }
  }
  const mag = event ? preferredMagnitude(event.magnitudes) : null
  if (mag) {
    const cleanType = mag.mag_type.replace(/[^A-Za-z0-9]/g, "")
    parts.push(`${cleanType}${mag.value.toFixed(1)}`)
  }
  parts.push(theme)
  return `${parts.join("_")}.png`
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
 * Pure-Rust headless location report preview & export dialog.
 * Lets the user toggle Dark / Light theme, inspect the 1920×1080 PNG,
 * copy the PNG straight to the clipboard, or save it via native dialog.
 */
export function ShareReportModal({ waitAutoId }: { waitAutoId?: string }) {
  const { t } = useLocale()
  const actions = useActions()
  const engine = useEngine()
  const { theme: appTheme } = useTheme()
  const { offsetSeconds } = useTimeZone()
  const event = useSessionSelector((state) => state.event)
  const ready =
    !waitAutoId || (event?.auto_id === waitAutoId && event.origin !== null)

  const [reportTheme, setReportTheme] = useState<ReportTheme>(() =>
    resolveInitialReportTheme(appTheme)
  )
  const [pngBase64, setPngBase64] = useState<string | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const [saving, setSaving] = useState(false)
  const [status, setStatus] = useState<string | null>(null)
  const copyTimer = useRef(0)

  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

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
    void engine
      .renderReportPng(reportTheme, offsetSeconds)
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
  }, [engine, reportTheme, offsetSeconds, ready, event?.revision])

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
        setStatus(t("share.copied_notice"))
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
    setSaving(true)
    setStatus(null)
    try {
      const defaultName = buildDefaultFileName(
        event,
        reportTheme,
        offsetSeconds
      )
      const saved = await engine.saveReportPng(
        reportTheme,
        offsetSeconds,
        defaultName
      )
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
          actions.closeModal()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/60 backdrop-blur-[2px]" />
        <Dialog.Popup
          data-modal="share_report"
          className="fixed top-1/2 left-1/2 z-50 flex w-[min(92vw,880px)] -translate-x-1/2 -translate-y-1/2 flex-col rounded-md border bg-panel text-xs shadow-2xl outline-none"
        >
          {/* Header */}
          <div className="flex items-center justify-between gap-2 border-b px-3.5 py-2.5">
            <div className="flex items-center gap-2">
              <Dialog.Title className="text-[13px] font-semibold">
                {t("share.title")}
              </Dialog.Title>
              <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                1920 × 1080 PNG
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
                    { id: "dark", label: t("share.theme_dark"), Icon: MoonIcon },
                    { id: "light", label: t("share.theme_light"), Icon: SunIcon },
                  ] as const
                ).map(({ id, label, Icon }) => {
                  const selected = reportTheme === id
                  return (
                    <button
                      key={id}
                      type="button"
                      role="radio"
                      aria-checked={selected}
                      data-share-theme={id}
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

          {/* 16:9 Live Preview */}
          <div className="p-3.5">
            <div className="relative aspect-video w-full overflow-hidden rounded border bg-background/80">
              {pngBase64 ? (
                <img
                  data-share-preview
                  src={`data:image/png;base64,${pngBase64}`}
                  alt={t("share.title")}
                  className={cn(
                    "size-full object-contain transition-opacity duration-150",
                    loading ? "opacity-50" : "opacity-100"
                  )}
                />
              ) : null}
              {loading ? (
                <div className="absolute inset-0 flex items-center justify-center gap-2 bg-background/40 text-muted-foreground">
                  <Spinner className="size-4" />
                  <span>{t("share.rendering")}</span>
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
            <span className="min-w-0 truncate text-[11px] text-muted-foreground">
              {status ?? t("share.hint")}
            </span>
            <div className="flex shrink-0 items-center gap-2">
              <Button
                data-ui="control"
                data-share-copy
                size="sm"
                variant="outline"
                disabled={loading || !pngBase64}
                onClick={() => void copyImage()}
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
                onClick={() => void saveImage()}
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
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  )
}
