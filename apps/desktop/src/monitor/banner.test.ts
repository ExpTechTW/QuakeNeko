import { expect, it, vi } from "vitest"

import type { AutoEventItem, MonitorPickItem } from "@/engine/client.ts"
import {
  ALERT_QUEUE_MAX,
  alertReviewRef,
  bannerOf,
  createAlertStore,
  dismissAlert,
  pushAlert,
} from "./banner.ts"

const AT = Date.UTC(2026, 10, 9, 19, 43, 20) / 1000

function item(id: string, extra: Partial<AutoEventItem> = {}): AutoEventItem {
  return {
    id,
    status: "open",
    revision: 1,
    created_at: AT + 30,
    updated_at: AT + 60,
    origin: {
      time: AT,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12,
      depth_fixed: false,
      depth_source: "free",
      rms: 0.2,
      quality: "B",
    },
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: null,
    path: null,
    ...extra,
  }
}

function pick(
  nslc: string,
  time: number,
  autoId: string | null
): MonitorPickItem {
  return {
    id: `${nslc}-${time}`,
    nslc,
    phase: "P",
    time,
    probability: 0.9,
    method: "auto",
    auto_id: autoId,
  }
}

const ids = (queue: readonly AutoEventItem[]) => queue.map((one) => one.id)

it("keeps alerts newest first, one per event, and drops the oldest past the cap", () => {
  let queue = pushAlert([], item("a"))
  queue = pushAlert(queue, item("b"))
  queue = pushAlert(queue, item("c"))
  expect(ids(queue)).toEqual(["c", "b", "a"])
  // The same event alerting again moves to the front with its new values.
  queue = pushAlert(queue, item("a", { revision: 4 }))
  expect(ids(queue)).toEqual(["a", "c", "b"])
  expect(queue[0]?.revision).toBe(4)

  let many: readonly AutoEventItem[] = []
  for (let i = 0; i < ALERT_QUEUE_MAX + 5; i += 1) {
    many = pushAlert(many, item(`e${i}`))
  }
  expect(many).toHaveLength(ALERT_QUEUE_MAX)
  expect(many[0]?.id).toBe(`e${ALERT_QUEUE_MAX + 4}`)
  expect(many.at(-1)?.id).toBe("e5")
})

it("dismissing shows the next alert; an unknown id changes nothing", () => {
  const queue = [item("c"), item("b"), item("a")]
  expect(ids(dismissAlert(queue, "c"))).toEqual(["b", "a"])
  expect(ids(dismissAlert(queue, "b"))).toEqual(["c", "a"])
  expect(dismissAlert(queue, "zz")).toBe(queue)
  expect(dismissAlert([], "a")).toEqual([])
})

it("the banner shows the newest alert with the count behind it, in the engine's latest values", () => {
  expect(bannerOf([], [])).toBeNull()
  const queue = [item("c"), item("b"), item("a")]
  expect(bannerOf(queue, [])).toEqual({ item: queue[0], more: 2 })
  expect(bannerOf([item("a")], [])?.more).toBe(0)
  // An update after the alert shows (a new magnitude, a withdrawal).
  const updated = item("c", {
    revision: 3,
    magnitude: { value: 3.9, type: "ML" },
    status: "withdrawn",
  })
  const view = bannerOf(queue, [item("x"), updated])
  expect(view?.item).toBe(updated)
  expect(view?.more).toBe(2)
})

it("the review reference names the event, its origin time and its picks' stations", () => {
  const picks = [
    pick("TW.SSLB..BHZ", AT + 7, "qn-a"),
    pick("TW.NACB..BHZ", AT + 5, "qn-a"),
    pick("TW.NACB..BHN", AT + 9, "qn-a"),
    pick("TW.YULB..BHZ", AT + 6, "qn-b"),
    pick("TW.TPUB..BHZ", AT + 4, null),
  ]
  expect(alertReviewRef(item("qn-a"), picks)).toEqual({
    kind: "auto",
    id: "qn-a",
    time: AT,
    stations: ["TW.NACB", "TW.SSLB"],
  })
  // Picks gone from the rolling window: no stations, the desk takes its own.
  expect(alertReviewRef(item("qn-c"), picks)).toEqual({
    kind: "auto",
    id: "qn-c",
    time: AT,
    stations: [],
  })
  expect(
    alertReviewRef(
      item("qn-d", { origin: { ...item("qn-d").origin, time: Number.NaN } }),
      []
    ).time
  ).toBeNull()
  // The input is not reordered.
  expect(picks[0]?.nslc).toBe("TW.SSLB..BHZ")
})

it("the store notifies on a change only", () => {
  const store = createAlertStore()
  const listener = vi.fn()
  const stop = store.subscribe(listener)
  store.push(item("a"))
  store.push(item("b"))
  expect(ids(store.get())).toEqual(["b", "a"])
  expect(listener).toHaveBeenCalledTimes(2)
  const before = store.get()
  store.dismiss("zz")
  expect(store.get()).toBe(before)
  expect(listener).toHaveBeenCalledTimes(2)
  store.dismiss("b")
  expect(ids(store.get())).toEqual(["a"])
  expect(listener).toHaveBeenCalledTimes(3)
  stop()
  store.dismiss("a")
  expect(store.get()).toEqual([])
  expect(listener).toHaveBeenCalledTimes(3)
})
