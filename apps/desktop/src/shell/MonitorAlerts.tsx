import { useEffect, useRef, useState } from "react"
import { XIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import type { AutoEventItem } from "@/engine/client.ts"
import { fill } from "@/i18n/index.ts"
import { deliverAlert, focusMainWindow, playTone } from "@/monitor/alert.ts"
import { alertBody, alertTitle } from "@/monitor/format.ts"
import {
  useEventActions,
  useLocale,
  useMonitor,
  useMonitorAlerts,
  useSessionSelector,
} from "@/state/provider.tsx"

/** Toasts kept on screen at once; the oldest goes first. */
export const TOAST_MAX = 4

interface Toast {
  id: string
  title: string
  body: string
}

/**
 * Turns each `monitor_alert` into a system notification inside Tauri, or a
 * toast in the browser harness and when notifications are denied (docs/
 * DESIGN.md, "Auto monitor", Notification). A toast stays until it is
 * clicked (which opens the event) or dismissed. Nothing here decides that an
 * event is worth an alert: only the engine's notice does.
 */
export function MonitorAlerts() {
  const { t } = useLocale()
  const { settings } = useMonitor()
  const events = useEventActions()
  const { offsetSeconds } = useTimeZone()
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  const monitor = useSessionSelector((state) => state.monitor)
  const [toasts, setToasts] = useState<Toast[]>([])
  const seenIds = useRef<Set<string> | null>(null)
  const alertedIds = useRef<Set<string>>(new Set())
  const poppedIds = useRef<Set<string>>(new Set())

  // Play a softer chime and optionally pop up the main window when a brand-new
  // live auto-location arrives (startup-restored and replay events never trigger).
  useEffect(() => {
    if (monitor === null) {
      return
    }
    if (seenIds.current === null) {
      seenIds.current = new Set(autoEvents.map((item) => item.id))
      for (const item of autoEvents) {
        poppedIds.current.add(item.id)
      }
      return
    }
    if (monitor.replay) {
      for (const item of autoEvents) {
        seenIds.current.add(item.id)
        poppedIds.current.add(item.id)
      }
      return
    }
    let hasNewBelowThreshold = false
    let shouldPopup = false
    for (const item of autoEvents) {
      if (seenIds.current.has(item.id)) {
        continue
      }
      seenIds.current.add(item.id)
      if (item.status === "withdrawn") {
        continue
      }
      if (!poppedIds.current.has(item.id)) {
        poppedIds.current.add(item.id)
        shouldPopup = true
      }
      if (alertedIds.current.has(item.id)) {
        continue
      }
      const mag = item.magnitude?.value
      const willAlert =
        mag !== undefined &&
        Number.isFinite(mag) &&
        mag >= settings.notify_magnitude
      if (!willAlert) {
        hasNewBelowThreshold = true
      }
    }
    if (hasNewBelowThreshold && settings.sound) {
      playTone("detected")
    }
    if (shouldPopup && settings.popup) {
      focusMainWindow(false)
    }
  }, [
    autoEvents,
    monitor,
    settings.notify_magnitude,
    settings.popup,
    settings.sound,
  ])

  useMonitorAlerts((item: AutoEventItem) => {
    alertedIds.current.add(item.id)
    seenIds.current?.add(item.id)
    if (settings.sound) {
      playTone("alert")
    }
    if (settings.popup && !poppedIds.current.has(item.id)) {
      poppedIds.current.add(item.id)
      focusMainWindow(true)
    }
    const text = (key: string, args: Record<string, string>) =>
      fill(t(key), args)
    const toast = {
      id: item.id,
      title: alertTitle(item, text),
      body: alertBody(item, offsetSeconds, text),
    }
    void deliverAlert({ title: toast.title, body: toast.body }).then((how) => {
      if (how !== "toast") {
        return
      }
      setToasts((list) =>
        [toast, ...list.filter((other) => other.id !== toast.id)].slice(
          0,
          TOAST_MAX
        )
      )
    })
  })

  if (toasts.length === 0) {
    return null
  }
  const dismiss = (id: string) =>
    setToasts((list) => list.filter((toast) => toast.id !== id))
  return (
    <div
      data-overlay="toast"
      className="pointer-events-none fixed right-3 bottom-[30px] z-50 flex w-72 flex-col gap-2"
    >
      {toasts.map((toast) => (
        <div
          key={toast.id}
          role="status"
          data-monitor-toast={toast.id}
          className="pointer-events-auto relative flex items-start overflow-hidden rounded-[3px] border bg-popover text-popover-foreground shadow-[0_8px_24px_rgb(0_0_0/0.35)]"
        >
          <span className="absolute inset-y-0 left-0 w-[2px] bg-accent" />
          <button
            type="button"
            data-monitor-toast-open
            title={t("monitor.toast_open")}
            className="flex min-w-0 flex-1 flex-col gap-0.5 py-1.5 pr-1 pl-3 text-left hover:bg-raised"
            onClick={() => {
              dismiss(toast.id)
              events.open({ kind: "open_auto_event", id: toast.id })
            }}
          >
            <span className="font-medium">{toast.title}</span>
            <span className="text-[11px] break-words text-muted-foreground">
              {toast.body}
            </span>
          </button>
          <button
            type="button"
            data-monitor-toast-close
            aria-label={t("monitor.toast_close")}
            title={t("monitor.toast_close")}
            className="m-1 flex size-5 shrink-0 items-center justify-center rounded-[3px] text-muted-foreground hover:bg-raised hover:text-foreground"
            onClick={() => dismiss(toast.id)}
          >
            <XIcon className="size-3" />
          </button>
        </div>
      ))}
    </div>
  )
}
