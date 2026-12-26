import { useEffect, useRef, useSyncExternalStore } from "react"
import { BellRingIcon, MapIcon, XIcon } from "lucide-react"

import { useTimeZone } from "@/components/timezone-provider.tsx"
import { Button } from "@/components/ui/button.tsx"
import { FOCUS_RING } from "@/components/ui/focus-ring.ts"
import type { AutoEventItem } from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { fill } from "@/i18n/index.ts"
import { deliverAlert, focusMainWindow, playTone } from "@/monitor/alert.ts"
import {
  alertReviewRef,
  alertStore,
  bannerOf,
  type AlertQueue,
} from "@/monitor/banner.ts"
import {
  alertBody,
  alertDepth,
  alertTitle,
  clockText,
  placeText,
} from "@/monitor/format.ts"
import { reviewEvent } from "@/state/review.ts"
import {
  useActions,
  useEngine,
  useLocale,
  useMonitor,
  useMonitorAlerts,
  useSessionSelector,
  useSessionStore,
} from "@/state/provider.tsx"

/**
 * The auto monitor's alert handler (docs/DESIGN.md, "Auto monitor",
 * Notification), mounted once by the live window. Each `monitor_alert`
 * plays the tone and raises the window when the settings say so, sends a
 * system notification inside Tauri (when permitted), and waits in the alert
 * queue that `AlertBanner` shows on top of the wave pane until the user
 * dismisses or reviews it. Nothing here decides that an event is worth an
 * alert: only the engine's notice does.
 */
export function MonitorAlerts() {
  const { t } = useLocale()
  const { settings } = useMonitor()
  const { offsetSeconds } = useTimeZone()
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  // Null until the monitor reports; its other values change with every cycle.
  const replaying = useSessionSelector((state) =>
    state.monitor ? state.monitor.replay !== null : null
  )
  const seenIds = useRef<Set<string> | null>(null)
  const alertedIds = useRef<Set<string>>(new Set())
  const poppedIds = useRef<Set<string>>(new Set())

  // Play a softer chime and optionally pop up the main window when a brand-new
  // live auto-location arrives (startup-restored and replay events never trigger).
  useEffect(() => {
    if (replaying === null) {
      return
    }
    if (seenIds.current === null) {
      seenIds.current = new Set(autoEvents.map((item) => item.id))
      for (const item of autoEvents) {
        poppedIds.current.add(item.id)
      }
      return
    }
    if (replaying) {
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
    replaying,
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
    // The system notification reaches a hidden or backgrounded window; the
    // banner stays in the window until the user deals with it.
    void deliverAlert({
      title: alertTitle(item, text),
      body: alertBody(item, offsetSeconds, text),
    })
    alertStore.push(item)
  })

  return null
}

function useAlertQueue(): AlertQueue {
  return useSyncExternalStore(alertStore.subscribe, alertStore.get)
}

/**
 * The alert banner on top of the wave pane (docs/DESIGN.md, "Wave pane"): the
 * newest waiting alert, `ML 3.4 自動定位 花蓮秀林 深 12 km 03:43:20`, with
 * `+n` for the alerts behind it. 審閱 (or Enter while the banner has focus)
 * hands the event to the review desk and dismisses it; 地圖 shows it on the
 * map; ✕ dismisses it. Either way the next alert shows.
 */
export function AlertBanner() {
  const { t } = useLocale()
  const engine = useEngine()
  const actions = useActions()
  const { offsetSeconds } = useTimeZone()
  const autoEvents = useSessionSelector((state) => state.autoEvents)
  const sessions = useSessionStore()
  const queue = useAlertQueue()
  const view = bannerOf(queue, autoEvents)
  if (!view) {
    return null
  }
  const { item, more } = view
  const text = (key: string, args: Record<string, string>) => fill(t(key), args)
  const review = () => {
    const id = item.id
    reviewEvent(engine, alertReviewRef(item, sessions.getState().monitorPicks))
      .then(() => alertStore.dismiss(id))
      .catch((error: unknown) => {
        reportToEngine("error", `openManualWindow: ${String(error)}`)
      })
  }
  const withdrawn = item.status === "withdrawn"
  return (
    <div
      role="group"
      tabIndex={0}
      aria-label={t("live.alert.label")}
      aria-keyshortcuts="Enter"
      title={t("live.alert.review_tip")}
      data-alert-banner={item.id}
      data-monitor-toast={item.id}
      className={`relative flex min-h-(--toolbar-h) shrink-0 animate-in items-center gap-1.5 overflow-hidden border-b border-warn/40 bg-warn/10 py-1 pr-1.5 pl-3 duration-150 fade-in-0 outline-none ${FOCUS_RING}`}
      onKeyDown={(key) => {
        if (
          key.key === "Enter" &&
          key.target === key.currentTarget &&
          !key.repeat
        ) {
          key.preventDefault()
          review()
        }
      }}
    >
      <span
        aria-hidden="true"
        className="absolute inset-y-0 left-0 w-[3px] bg-warn"
      />
      <BellRingIcon
        aria-hidden="true"
        className="size-3.5 shrink-0 text-warn"
      />
      <span
        role="alert"
        data-ui="label"
        data-alert-text
        className="min-w-0 flex-1 truncate"
      >
        <span
          data-alert-title
          title={
            item.magnitude?.lower_bound === true
              ? t("event.mag_lower_bound")
              : undefined
          }
          className="font-semibold"
        >
          {alertTitle(item, text)}
        </span>{" "}
        <span data-alert-place>{placeText(item)}</span>{" "}
        <span data-alert-depth className="tabular-nums">
          {alertDepth(item, text)}
        </span>{" "}
        <span data-alert-time className="font-mono tabular-nums">
          {clockText(item.origin.time, offsetSeconds)}
        </span>
        {withdrawn ? (
          <>
            {" "}
            <span data-alert-status className="text-muted-foreground">
              {t("monitor.status_withdrawn")}
            </span>
          </>
        ) : null}
      </span>
      {more > 0 ? (
        <span
          data-ui="label"
          data-alert-more={more}
          title={text("live.alert.more_tip", { n: String(more) })}
          className="shrink-0 rounded-[3px] border border-warn/50 px-1 font-mono text-ui-sm leading-[16px] tabular-nums"
        >
          +{more}
        </span>
      ) : null}
      <Button
        data-ui="control"
        data-alert-review
        data-monitor-toast-open
        size="sm"
        variant="default"
        title={t("live.alert.review_tip")}
        onClick={review}
      >
        {t("live.alert.review")}
        <span aria-hidden="true" className="font-mono opacity-75">
          ⏎
        </span>
      </Button>
      <Button
        data-ui="control"
        data-alert-map
        size="sm"
        variant="outline"
        title={t("wave.show_map")}
        onClick={() =>
          actions.showOnMap({ lat: item.origin.lat, lon: item.origin.lon })
        }
      >
        <MapIcon />
        {t("panel.map")}
      </Button>
      <Button
        data-ui="control"
        data-alert-dismiss
        data-monitor-toast-close
        size="icon"
        variant="ghost"
        aria-label={t("monitor.toast_close")}
        title={t("monitor.toast_close")}
        className="text-muted-foreground"
        onClick={() => alertStore.dismiss(item.id)}
      >
        <XIcon />
      </Button>
    </div>
  )
}
