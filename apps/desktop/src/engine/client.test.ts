import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { MockEngine, taiwanBhzRows, type EventView } from "./client.ts"
import { decodeFrame } from "./frame.ts"

it("replays frames and remembers the viewport", async () => {
  const engine = new MockEngine()
  const got: ArrayBuffer[] = []
  await engine.subscribeFrames((bytes) => {
    got.push(bytes)
  })
  const file = readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      "../../../../crates/qn-engine/tests/fixtures/frame_v1.bin"
    )
  )
  const bytes = new ArrayBuffer(file.byteLength)
  new Uint8Array(bytes).set(file)
  engine.pushFrame(bytes)
  expect(got).toEqual([bytes])

  await engine.setViewport({
    id: "main",
    rows: taiwanBhzRows(),
    window: { kind: "live", span_s: 120 },
    px_width: 800,
    display: { utc_offset_secs: 28800 },
  })
  expect(engine.viewports.get("main")?.rows).toHaveLength(8)
  expect(engine.viewports.get("main")?.px_width).toBe(800)

  const frame = decodeFrame(bytes)
  await engine.frameDrawn(frame)
  expect(engine.drawn).toHaveLength(1)
  await engine.connect()
  expect(engine.connected).toBe(true)
  await engine.disconnect()
  expect(engine.connected).toBe(false)
  await engine.removeViewport("main")
  expect(engine.viewports.has("main")).toBe(false)
})

it("records an event command", async () => {
  const engine = new MockEngine()
  await engine.event({ type: "close_event" })
  await engine.event({ type: "auto_pick", method: "phasenet" })
  await engine.event({ type: "cancel_job" })
  expect(engine.events).toEqual([
    { type: "close_event" },
    { type: "auto_pick", method: "phasenet" },
    { type: "cancel_job" },
  ])
})

it("publishes job progress for the page to draw", async () => {
  const engine = new MockEngine()
  const seen: EventView[] = []
  await engine.subscribeEvents((notice) => {
    if (notice.type === "event") {
      seen.push(notice.event)
    }
  })
  const event = blankEvent({
    pending: "picking",
    progress: { stage: "picking", done: 2, total: 8 },
  })
  engine.pushEvent({ type: "event", event })
  expect(seen.at(-1)?.progress).toEqual({ stage: "picking", done: 2, total: 8 })
  expect(seen.at(-1)?.pending).toBe("picking")
})

function blankEvent(extra: Partial<EventView>): EventView {
  return {
    mode: "analyze",
    window: { t0: 0, t1: 120 },
    channels: [],
    picks: [],
    origin: null,
    magnitudes: [],
    start: null,
    prerequisites: { locate: null, autopick: null, magnitudes: null },
    pending: null,
    progress: null,
    message: null,
    rejected: null,
    associated: null,
    tables: { requested: 0, ready: 0, pending: 0, building: 0, failed: 0 },
    fallback_1d: false,
    ...extra,
  }
}
