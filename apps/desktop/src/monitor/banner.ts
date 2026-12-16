import type {
  AutoEventItem,
  MonitorPickItem,
  ReviewRef,
} from "@/engine/client.ts"
import { pickStations } from "@/state/review.ts"

/**
 * The monitor wall's alert banner (docs/UI_REDESIGN.md 3.1, docs/DESIGN.md
 * "Auto monitor", Notification): each `monitor_alert` waits in a queue until
 * the user dismisses or reviews it. The banner shows the newest one and how
 * many more wait; dismissing it shows the next. Nothing here decides that an
 * event deserves an alert: only the engine's notice does.
 */

/** Alerts kept waiting; past this many the oldest goes. */
export const ALERT_QUEUE_MAX = 50

/** The waiting alerts, newest first. */
export type AlertQueue = readonly AutoEventItem[]

/** `queue` with `item` first; an alert for the same event is replaced. */
export function pushAlert(queue: AlertQueue, item: AutoEventItem): AlertQueue {
  return [item, ...queue.filter((other) => other.id !== item.id)].slice(
    0,
    ALERT_QUEUE_MAX
  )
}

/** `queue` without the alert for event `id`; `queue` itself when absent. */
export function dismissAlert(queue: AlertQueue, id: string): AlertQueue {
  return queue.some((item) => item.id === id)
    ? queue.filter((item) => item.id !== id)
    : queue
}

/** What the banner draws: one event and how many more alerts wait. */
export interface BannerView {
  item: AutoEventItem
  more: number
}

/**
 * The newest waiting alert, or null. Its values are the engine's latest for
 * that event (`latest`, the `auto_events` list) when it is still listed, so
 * an update after the alert (magnitude, place, a withdrawal) shows; else the
 * alert as it came.
 */
export function bannerOf(
  queue: AlertQueue,
  latest: readonly AutoEventItem[]
): BannerView | null {
  const first = queue[0]
  if (!first) {
    return null
  }
  const item = latest.find((other) => other.id === first.id) ?? first
  return { item, more: queue.length - 1 }
}

/**
 * The review reference of an automatic event: its id and origin time, and
 * the `NET.STA` of the monitor's picks associated with it, earliest pick
 * first (empty when the rolling pick window no longer holds them: the review
 * desk then fetches on its own station selection).
 */
export function alertReviewRef(
  item: Pick<AutoEventItem, "id" | "origin">,
  picks: readonly Pick<MonitorPickItem, "nslc" | "time" | "auto_id">[]
): ReviewRef {
  const own = picks
    .filter((pick) => pick.auto_id === item.id)
    .sort((a, b) => a.time - b.time)
  const time = item.origin.time
  return {
    kind: "auto",
    id: item.id,
    time: Number.isFinite(time) ? time : null,
    stations: pickStations(own),
  }
}

/** The page's alert queue: one per window, shared by its handler and banner. */
export interface AlertStore {
  get(): AlertQueue
  push(item: AutoEventItem): void
  dismiss(id: string): void
  subscribe(listener: () => void): () => void
}

export function createAlertStore(): AlertStore {
  let queue: AlertQueue = []
  const listeners = new Set<() => void>()
  const set = (next: AlertQueue) => {
    if (next === queue) {
      return
    }
    queue = next
    for (const listener of listeners) {
      listener()
    }
  }
  return {
    get: () => queue,
    push: (item) => set(pushAlert(queue, item)),
    dismiss: (id) => set(dismissAlert(queue, id)),
    subscribe(listener) {
      listeners.add(listener)
      return () => {
        listeners.delete(listener)
      }
    },
  }
}

/**
 * This window's alert queue. The handler (`MonitorAlerts`, mounted once by
 * the app) fills it and the banner (in the wave pane, which mounts again
 * when the compact layout switches) reads it, so an alert outlives a remount.
 */
export const alertStore: AlertStore = createAlertStore()
