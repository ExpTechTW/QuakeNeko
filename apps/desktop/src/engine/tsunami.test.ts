import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"

import { decodeField, TSUNAMI_FIELDS, type TsunamiRunView } from "./tsunami.ts"
import { base64Bytes, tsunamiClient } from "./tsunamiClient.ts"
import { MockTsunami, mockEventRequest } from "./tsunamiMock.ts"

function fieldBytes(head: number[], values: number[]): ArrayBuffer {
  const bytes = new ArrayBuffer(64 + values.length * 4)
  const view = new DataView(bytes)
  head.forEach((v, i) => view.setFloat64(i * 8, v, true))
  values.forEach((v, i) => view.setFloat32(64 + i * 4, v, true))
  return bytes
}

describe("the bytes of a field", () => {
  it("are eight numbers and the values", () => {
    const picture = decodeField(
      fieldBytes([140, 190, -10, 40, 2, 1, 900, 0], [1.5, Number.NaN])
    )
    expect(picture).toMatchObject({
      west: 140,
      east: 190,
      south: -10,
      north: 40,
      width: 2,
      height: 1,
      time_s: 900,
    })
    expect([...picture.data]).toEqual([1.5, Number.NaN])
  })

  it("without a moment have no time", () => {
    const head = [0, 1, 0, 1, 1, 1, Number.NaN, 0]
    expect(decodeField(fieldBytes(head, [0])).time_s).toBeNull()
  })

  it("that do not fit are refused", () => {
    expect(() => decodeField(new ArrayBuffer(8))).toThrow("no header")
    expect(() =>
      decodeField(fieldBytes([0, 1, 0, 1, 3, 1, 0, 0], [1, 2]))
    ).toThrow("does not fit")
    expect(() =>
      decodeField(fieldBytes([0, 1, 0, 1, Number.NaN, 1, 0, 0], [1]))
    ).toThrow("does not fit")
  })
})

describe("the commands", () => {
  it("have the engine's names and arguments", async () => {
    const calls: [string, unknown][] = []
    const client = tsunamiClient((command, args) => {
      calls.push([command, args])
      return Promise.resolve(null)
    })
    const request = mockEventRequest()
    await client.open()
    await client.open({ kind: "auto", id: "a1" })
    await client.catalog()
    await client.resolve(request)
    await client.start(request)
    await client.request(3)
    await client.cancel(3)
    await client.close(3)
    await client.outcome(3)
    await client.field(3, "surface", 0)
    await client.field(3, "surface", 0, 5)
    await client.renderPng(3, "dark", 28800)
    await client.savePng(3, "light", 28800, "a.png")
    expect(calls).toEqual([
      ["open_tsunami_window", { prefill: null }],
      ["open_tsunami_window", { prefill: { kind: "auto", id: "a1" } }],
      ["tsunami_catalog", undefined],
      ["tsunami_resolve", { request }],
      ["tsunami_start", { request }],
      ["tsunami_request", { id: 3 }],
      ["tsunami_cancel", { id: 3 }],
      ["tsunami_close", { id: 3 }],
      ["tsunami_outcome", { id: 3 }],
      ["tsunami_field", { id: 3, field: "surface", grid: 0, frame: undefined }],
      ["tsunami_field", { id: 3, field: "surface", grid: 0, frame: 5 }],
      ["render_tsunami_png", { id: 3, theme: "dark", tzOffsetSecs: 28800 }],
      [
        "save_tsunami_png",
        { id: 3, theme: "light", tzOffsetSecs: 28800, defaultName: "a.png" },
      ],
    ])
  })

  it("take a field as bytes or, over the bridge, as base64", async () => {
    const bytes = fieldBytes([0, 1, 0, 1, 1, 1, 0, 0], [2])
    const text = btoa(String.fromCharCode(...new Uint8Array(bytes)))
    expect(new Uint8Array(base64Bytes(text))).toEqual(new Uint8Array(bytes))
    for (const answer of [bytes, text]) {
      const client = tsunamiClient(() => Promise.resolve(answer))
      const picture = decodeField(await client.field(1, "depth", 0))
      expect(picture.data[0]).toBe(2)
    }
  })
})

describe("the mock's run", () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })
  afterEach(() => {
    vi.useRealTimers()
  })

  it("waits, goes through the stages and ends with every field", async () => {
    const seen: TsunamiRunView[][] = []
    const mock = new MockTsunami(({ runs }) => seen.push(runs))
    mock.columns = 40
    const { id } = await mock.start(mockEventRequest())
    const second = await mock.start(mockEventRequest())
    expect(seen.at(-1)!.map((run) => run.state)).toEqual(["queued", "queued"])
    vi.advanceTimersByTime(4600)
    const states = seen.map((runs) => runs[0]!)
    expect(states.at(-1)!.state).toBe("done")
    expect([...new Set(states.map((run) => run.stage))]).toEqual([
      null,
      "bathymetry",
      "source",
      "solve",
      "results",
    ])
    // One at a time: the second waited for the first.
    for (const runs of seen) {
      expect(
        runs.filter((run) => run.state === "running").length
      ).toBeLessThanOrEqual(1)
    }
    const frames = states.map((run) => run.frame)
    expect(frames).toEqual(frames.toSorted((a, b) => a - b))

    const outcome = await mock.outcome(id)
    expect(outcome.grids).toHaveLength(2)
    expect(outcome.zones.length).toBeGreaterThan(5)
    expect(outcome.zones[0]!.class).toMatch(/^(jp|tw)_/)
    for (const field of TSUNAMI_FIELDS) {
      const grid = field === "surface" ? 0 : 1
      const picture = decodeField(await mock.field(id, field, grid, 4))
      expect(picture.data.some((v) => Number.isFinite(v))).toBe(true)
    }
    await mock.cancel(second.id)
    await mock.cancel(id)
    expect(seen.at(-1)!.map((run) => run.state)).toEqual(["done", "cancelled"])
    await mock.close(id)
    expect(seen.at(-1)!.map((run) => run.id)).toEqual([second.id])
    await expect(mock.outcome(id)).rejects.toThrow()
  })

  it("shows the newest moment only while it goes on", async () => {
    let runs: TsunamiRunView[] = []
    const mock = new MockTsunami((notice) => {
      runs = notice.runs
    })
    mock.columns = 40
    const { id } = await mock.start(mockEventRequest())
    await expect(mock.field(id, "depth", 0)).resolves.toBeDefined()
    vi.advanceTimersByTime(2000)
    expect(runs[0]!.stage).toBe("solve")
    await expect(mock.field(id, "max_eta", 0)).rejects.toThrow()
    const picture = decodeField(await mock.field(id, "surface", 0))
    expect(picture.time_s).toBeGreaterThan(0)
  })
})
