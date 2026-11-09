import { readFileSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { expect, it } from "vitest"

import { MockEngine, taiwanBhzRows } from "./client.ts"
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
  expect(engine.events).toEqual([
    { type: "close_event" },
    { type: "auto_pick", method: "phasenet" },
  ])
})
