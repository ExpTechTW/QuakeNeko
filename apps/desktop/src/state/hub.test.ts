import { expect, it, vi } from "vitest"

import {
  defaultConfigView,
  MockEngine,
  type AutoEventItem,
  type EngineNotice,
} from "@/engine/client.ts"
import { NoticeHub, noticeHub, RETAINED_NOTICES } from "./hub.ts"

const status = (phase: string): EngineNotice => ({
  type: "status",
  source: "EarthScope",
  phase,
  detail: "",
})

const stats = (now: number): EngineNotice => ({
  type: "stats",
  packets_per_s: 1,
  median_latency_s: null,
  now,
  ntp: { synced: true, offset_s: 0, server: "ntp.test" },
  latency: [],
})

const config = (revision: number): EngineNotice => ({
  type: "config",
  config: { ...defaultConfigView(), revision },
})

const alert: EngineNotice = {
  type: "monitor_alert",
  event: { id: "auto-1" } as AutoEventItem,
}

it("makes one subscribeEvents call per webview", async () => {
  const engine = new MockEngine()
  const subscribe = vi.spyOn(engine, "subscribeEvents")
  const hub = noticeHub(engine)
  expect(noticeHub(engine)).toBe(hub)
  hub.listen(() => {})
  await hub.start()
  hub.listen(() => {})
  await noticeHub(engine).start()
  expect(subscribe).toHaveBeenCalledTimes(1)

  // A page that made a new engine (a reload) gets its own hub.
  const other = new MockEngine()
  expect(noticeHub(other)).not.toBe(hub)
  expect(noticeHub(other).engine).toBe(other)
})

it("subscribes only when started", () => {
  const engine = new MockEngine()
  const subscribe = vi.spyOn(engine, "subscribeEvents")
  const hub = new NoticeHub(engine)
  hub.listen(() => {})
  expect(subscribe).not.toHaveBeenCalled()
  void hub.start()
  expect(subscribe).toHaveBeenCalledTimes(1)
})

it("fans every notice out to every listener, in order, until it stops", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const a: EngineNotice[] = []
  const b: EngineNotice[] = []
  hub.listen((notice) => a.push(notice))
  const stopB = hub.listen((notice) => b.push(notice))
  void hub.start()
  engine.pushEvent(status("connecting"))
  engine.pushEvent(stats(10))
  stopB()
  engine.pushEvent(status("connected"))
  expect(a).toEqual([status("connecting"), stats(10), status("connected")])
  expect(b).toEqual([status("connecting"), stats(10)])
})

it("gives a listener added before start what the engine sends at subscribe", () => {
  const engine = new MockEngine()
  engine.pushEvent(status("connected"))
  engine.pushEvent(stats(10))
  engine.pushEvent(stats(11))
  const hub = new NoticeHub(engine)
  const seen: EngineNotice[] = []
  hub.listen((notice) => seen.push(notice))
  void hub.start()
  // The mock replays everything it ever sent, as before the hub.
  expect(seen).toEqual([status("connected"), stats(10), stats(11)])
})

it("gives a late listener the latest retained notices, in the engine's order, then the last", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  void hub.start()
  const sources: EngineNotice = { type: "sources", sources: [] }
  engine.pushEvent(stats(10))
  engine.pushEvent(status("connecting"))
  engine.pushEvent(config(1))
  engine.pushEvent(sources)
  engine.pushEvent(status("connected"))
  engine.pushEvent(config(2))
  engine.pushEvent(stats(11))
  engine.pushEvent(alert)

  const late: EngineNotice[] = []
  hub.listen((notice) => late.push(notice))
  // config before status before sources, as `RETAINED` replays them; the last
  // notice (stats) after them; the alert never.
  expect(late).toEqual([config(2), status("connected"), sources, stats(11)])

  // Then it gets live notices like the others.
  engine.pushEvent(stats(12))
  expect(late.at(-1)).toEqual(stats(12))
})

it("never replays a review hand-off to a late listener", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  void hub.start()
  const review: EngineNotice = {
    type: "review",
    event: { kind: "auto", id: "qn-a", time: 10, stations: ["TW.NACB"] },
  }
  const early: EngineNotice[] = []
  hub.listen((notice) => early.push(notice))
  engine.pushEvent(stats(10))
  engine.pushEvent(review)
  expect(early).toEqual([stats(10), review])
  // A listener added afterwards does not load the event a second time.
  const late: EngineNotice[] = []
  hub.listen((notice) => late.push(notice))
  expect(late).toEqual([stats(10)])
})

it("does not replay the last notice twice when it is a retained one", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  void hub.start()
  engine.pushEvent(stats(10))
  engine.pushEvent(status("connected"))
  expect(hub.replay()).toEqual([status("connected")])
})

it("keeps the same retained kinds as the shell", () => {
  expect(RETAINED_NOTICES).toEqual([
    "config",
    "responses",
    "status",
    "sources",
    "stations",
    "catalog",
    "saved_events",
    "monitor",
    "auto_events",
    "monitor_picks",
    "monitor_circles",
    "mseed_loaded",
    "history",
    "station_qc",
    "tsunami",
    "problem",
    "event",
  ])
})

it("runs every listener when one throws, then throws the first error", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const seen: EngineNotice[] = []
  hub.listen(() => {
    throw new Error("first")
  })
  hub.listen(() => {
    throw new Error("second")
  })
  hub.listen((notice) => seen.push(notice))
  void hub.start()
  expect(() => engine.pushEvent(stats(1))).toThrow("first")
  expect(seen).toEqual([stats(1)])
})

it("does not call a listener removed by another listener during a notice", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const seen: string[] = []
  let stopB = () => {}
  hub.listen(() => {
    seen.push("a")
    stopB()
  })
  stopB = hub.listen(() => seen.push("b"))
  void hub.start()
  engine.pushEvent(stats(1))
  expect(seen).toEqual(["a"])
})
