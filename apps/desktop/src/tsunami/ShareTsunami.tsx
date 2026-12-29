import { useEffect, useState } from "react"
import { CheckIcon, CopyIcon, DownloadIcon } from "lucide-react"

import { useResolvedTheme } from "@/components/theme-provider.tsx"
import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { Dialog } from "@/components/ui/dialog.tsx"
import { Spinner } from "@/components/ui/spinner.tsx"
import type { ReportTheme } from "@/engine/client.ts"
import type { TsunamiClient } from "@/engine/tsunamiClient.ts"
import { ShareHeader, useSharePng } from "@/shell/sharePng.tsx"
import { useLocale } from "@/state/provider.tsx"
import { cn } from "cn"

/** `tsunami_name_dark.png` without what a file name cannot hold. */
export function shareFileName(name: string, theme: ReportTheme): string {
  const plain = name
    .replace(/[\\/:*?"<>|\s]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .slice(0, 60)
  return (
    ["tsunami", plain, theme].filter((part) => part !== "").join("_") + ".png"
  )
}

/** The share picture of a finished run, drawn by the engine. */
export function ShareTsunami({
  client,
  run,
  name,
  onClose,
}: {
  client: TsunamiClient
  run: number
  /** For the file name. */
  name: string
  onClose: () => void
}) {
  const { t } = useLocale()
  const { offsetSeconds } = useTimeZone()
  const [theme, setTheme] = useState<ReportTheme>(useResolvedTheme())
  const [png, setPng] = useState<string | null>(null)
  const [size, setSize] = useState<string | null>(null)
  const [rendering, setRendering] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const { copied, saving, status, setStatus, copy, save } = useSharePng(
    t,
    t("tsunami.share_copied"),
    t("tsunami.share_saved")
  )

  useEffect(() => {
    let current = true
    setRendering(true)
    setError(null)
    setStatus(null)
    client
      .renderPng(run, theme, offsetSeconds)
      .then((found) => {
        if (current) {
          setPng(found)
        }
      })
      .catch((caught: unknown) => {
        if (current) {
          setPng(null)
          setError(caught instanceof Error ? caught.message : String(caught))
        }
      })
      .finally(() => {
        if (current) {
          setRendering(false)
        }
      })
    return () => {
      current = false
    }
  }, [client, run, theme, offsetSeconds, setStatus])

  return (
    <Dialog
      size="full"
      data-modal="share_tsunami"
      className="flex max-h-[92vh] flex-col p-0"
      onOpenChange={(open) => {
        if (!open) {
          onClose()
        }
      }}
    >
      <ShareHeader
        t={t}
        title={t("tsunami.share_title")}
        size={size ?? ""}
        theme={theme}
        themeAttr="data-tsunami-share-theme"
        onTheme={setTheme}
      />
      <div className="relative min-h-48 flex-1 overflow-auto p-3.5">
        {png !== null ? (
          <img
            data-tsunami-share-preview
            src={`data:image/png;base64,${png}`}
            alt={t("tsunami.share_title")}
            className={cn(
              "w-full rounded-[3px] border transition-opacity duration-150",
              rendering && "opacity-45"
            )}
            onLoad={(event) => {
              const { naturalWidth, naturalHeight } = event.currentTarget
              setSize(`${naturalWidth} × ${naturalHeight}`)
            }}
          />
        ) : null}
        {rendering ? (
          <div className="absolute inset-0 flex items-center justify-center gap-2 text-muted-foreground">
            <Spinner className="size-4" />
            {t("tsunami.share_rendering")}
          </div>
        ) : error !== null ? (
          <div
            role="alert"
            className="absolute inset-0 flex items-center justify-center p-4 text-center text-danger"
          >
            {error}
          </div>
        ) : null}
      </div>
      <div className="flex items-center justify-between gap-2 border-t px-3.5 py-2.5">
        <span className="min-w-0 truncate text-ui-sm text-muted-foreground">
          {status ?? ""}
        </span>
        <div className="flex shrink-0 items-center gap-2">
          <Button
            size="xs"
            variant="outline"
            disabled={png === null || rendering}
            onClick={() => void copy(png ?? "")}
          >
            {copied ? <CheckIcon className="text-ok" /> : <CopyIcon />}
            {copied ? t("share.copied") : t("share.copy")}
          </Button>
          <Button
            size="xs"
            data-tsunami-share-save
            disabled={png === null || rendering || saving}
            onClick={() =>
              void save(() =>
                client.savePng(
                  run,
                  theme,
                  offsetSeconds,
                  shareFileName(name, theme)
                )
              )
            }
          >
            <DownloadIcon />
            {t("share.save")}
          </Button>
        </div>
      </div>
    </Dialog>
  )
}
