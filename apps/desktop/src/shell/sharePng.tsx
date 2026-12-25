import { useEffect, useRef, useState } from "react"
import { MoonIcon, SunIcon } from "lucide-react"

import { DialogClose, DialogTitle } from "@/components/ui/dialog.tsx"
import { Segmented, SegmentedItem } from "@/components/ui/segmented.tsx"
import type { ReportTheme } from "@/engine/client.ts"
import { cn } from "cn"

function errorText(error: unknown, fallback = String(error)): string {
  return error instanceof Error ? error.message : fallback
}

/**
 * What a share dialog does with its PNG: copies it to the clipboard or saves
 * it, and `status`, the footer's line on how that went.
 */
export function useSharePng(
  t: (key: string) => string,
  copiedNotice: string,
  savedNotice: string
) {
  const [copied, setCopied] = useState(false)
  const [saving, setSaving] = useState(false)
  const [status, setStatus] = useState<string | null>(null)
  const copyTimer = useRef(0)

  useEffect(() => () => window.clearTimeout(copyTimer.current), [])

  const copy = async (base64: string) => {
    try {
      const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0))
      if (
        typeof ClipboardItem !== "undefined" &&
        navigator.clipboard &&
        typeof navigator.clipboard.write === "function"
      ) {
        await navigator.clipboard.write([
          new ClipboardItem({
            "image/png": new Blob([bytes], { type: "image/png" }),
          }),
        ])
        setCopied(true)
        setStatus(copiedNotice)
        window.clearTimeout(copyTimer.current)
        copyTimer.current = window.setTimeout(() => setCopied(false), 1800)
      } else {
        setStatus(t("share.copy_unsupported"))
      }
    } catch (error) {
      setStatus(errorText(error, t("share.copy_failed")))
    }
  }

  /** Runs `write`, which gives the saved path, or null when cancelled. */
  const save = async (write: () => Promise<string | null>) => {
    setSaving(true)
    setStatus(null)
    try {
      if (await write()) {
        setStatus(savedNotice)
      }
    } catch (error) {
      setStatus(errorText(error))
    } finally {
      setSaving(false)
    }
  }

  return { copied, saving, status, setStatus, copy, save }
}

/** A share dialog's header: its title, the picture's size, the theme choice and 關閉. */
export function ShareHeader({
  t,
  title,
  size,
  theme,
  themeAttr,
  onTheme,
}: {
  t: (key: string) => string
  title: string
  size: string
  theme: ReportTheme
  /** The `data-*` attribute that names each theme button. */
  themeAttr: string
  onTheme: (theme: ReportTheme) => void
}) {
  return (
    <div className="flex items-center justify-between gap-2 border-b px-3.5 py-2.5">
      <div className="flex items-center gap-2">
        <DialogTitle className="text-ui-lg font-semibold">{title}</DialogTitle>
        <span className="rounded bg-raised px-1.5 py-0.5 font-mono text-micro text-muted-foreground">
          {size} PNG
        </span>
      </div>
      <div className="flex items-center gap-2">
        <Segmented<ReportTheme>
          aria-label={t("share.theme")}
          value={theme}
          className="inline-flex items-center rounded border bg-background p-0.5"
        >
          {(
            [
              { id: "dark", label: t("share.theme_dark"), Icon: MoonIcon },
              { id: "light", label: t("share.theme_light"), Icon: SunIcon },
            ] as const
          ).map(({ id, label, Icon }) => (
            <SegmentedItem
              key={id}
              value={id}
              plain
              {...{ [themeAttr]: id }}
              onClick={() => onTheme(id)}
              className={(pressed) =>
                cn(
                  "inline-flex h-[calc(var(--control-h)+2px)] items-center gap-1 rounded-[3px] px-2 text-ui-sm font-medium transition-colors",
                  pressed
                    ? "bg-[var(--accent)] text-black"
                    : "text-muted-foreground hover:text-foreground"
                )
              }
            >
              <Icon className="size-3" />
              {label}
            </SegmentedItem>
          ))}
        </Segmented>
        <DialogClose
          data-ui="control"
          className="rounded px-1.5 py-0.5 text-ui-sm text-muted-foreground hover:bg-raised hover:text-foreground"
        >
          {t("action.close")}
        </DialogClose>
      </div>
    </div>
  )
}
