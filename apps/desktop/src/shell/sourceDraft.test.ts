import { expect, it } from "vitest"

import { BUILTIN_SOURCES, type ConfigSource } from "@/engine/client.ts"
import { SOURCE_PRESETS } from "@/engine/sources.ts"
import {
  dropMove,
  emptyDraft,
  enabledInOrder,
  needsProbe,
  nextSourceId,
  presetSource,
  probeKey,
  savedSource,
} from "./sourceDraft.ts"

const ID = /^[A-Za-z0-9._-]{1,64}$/

function source(id: string, enabled = true): ConfigSource {
  return { ...BUILTIN_SOURCES[0]!, id, name: id, enabled, streams: [] }
}

it("new drafts and presets get ids the engine accepts", () => {
  const ids = [
    nextSourceId("custom"),
    nextSourceId("日本 / x"),
    nextSourceId(""),
    emptyDraft("fdsn").id,
    ...SOURCE_PRESETS.map((p) => presetSource(p).id),
  ]
  for (const id of ids) {
    expect(id).toMatch(ID)
  }
  expect(new Set(ids).size).toBe(ids.length)
})

it("an empty draft and a preset start enabled with the protocol's transports", () => {
  expect(emptyDraft("fdsn")).toMatchObject({
    protocol: "fdsn",
    endpoint: "https://",
    poll_secs: 15,
    use_seedlink: false,
    use_fdsn: true,
  })
  expect(emptyDraft("winston").endpoint).toBe("127.0.0.1:16022")
  const geofon = presetSource(SOURCE_PRESETS[0]!)
  expect(geofon).toMatchObject({
    name: "GEOFON (GFZ)",
    enabled: true,
    auto_connect: true,
    use_seedlink: true,
    use_fdsn: true,
    streams: [],
  })
  const local = presetSource(
    SOURCE_PRESETS.find((p) => p.name === "Local SeedLink")!
  )
  expect(local.use_fdsn).toBe(false)
})

it("saving needs a connection test for a new, changed or enabled source", () => {
  const saved = source("a", false)
  const key = probeKey(saved)
  expect(needsProbe(saved, true, null)).toBe(true)
  expect(needsProbe(saved, false, key)).toBe(false)
  expect(needsProbe({ ...saved, name: "Renamed" }, false, key)).toBe(false)
  expect(needsProbe({ ...saved, endpoint: "other:18000" }, false, key)).toBe(
    true
  )
  expect(needsProbe({ ...saved, enabled: true }, false, key)).toBe(true)
  expect(probeKey({ ...saved, auto_connect: false })).toBe(key)
})

it("the saved source keeps the stored streams and is normalised", () => {
  const stored = { ...source("a"), streams: ["TW.NACB.--.BHZ"] }
  const draft = { ...stored, name: "  New name  ", poll_secs: 1 }
  expect(savedSource(draft, [stored])).toEqual({
    ...stored,
    name: "New name",
    poll_secs: 3,
    streams: ["TW.NACB.--.BHZ"],
  })
  expect(savedSource({ ...draft, id: "new" }, [stored])?.streams).toEqual([])
  expect(savedSource({ ...draft, endpoint: "  " }, [stored])).toBeNull()
})

it("a drag shows its order and drops as one source_move", () => {
  const list = [source("a"), source("off", false), source("b"), source("c")]
  expect(enabledInOrder(list, null).map((s) => s.id)).toEqual(["a", "b", "c"])
  expect(enabledInOrder(list, ["c", "a", "b"]).map((s) => s.id)).toEqual([
    "c",
    "a",
    "b",
  ])
  // A source enabled meanwhile keeps its place after the drag's order.
  expect(enabledInOrder(list, ["b", "a"]).map((s) => s.id)).toEqual([
    "b",
    "a",
    "c",
  ])

  expect(dropMove(list, ["c", "a", "b"], "c")).toEqual({ id: "c", before: "a" })
  expect(dropMove(list, ["b", "c", "a"], "a")).toEqual({
    id: "a",
    before: null,
  })
  expect(dropMove(list, ["a", "b", "c"], "a")).toBeNull()
  expect(dropMove(list, ["b", "a", "c"], "x")).toBeNull()
})
