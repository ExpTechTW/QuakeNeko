import { expect, it, vi } from "vitest"

import {
  defaultConfigView,
  MockEngine,
  type AvailableServerStation,
  type EngineNotice,
} from "@/engine/client.ts"
import { NoticeHub } from "../hub.ts"
import { type KeyValueStore } from "../workspace.ts"
import { WORKSPACE_STORAGE_KEY as WORKSPACE_KEY } from "./storage.ts"
import { importedKeysOf, LEGACY_SECTIONS, legacyImportOf } from "./index.ts"
import section, {
  connectRowInference,
  inferSubscriptionsFromRows,
  legacyPins,
  readSavedSubscriptions,
  rowInferenceOwed,
  storedPin,
  SUBSCRIPTIONS_STORAGE_KEY,
  writeSavedSubscriptions,
} from "./subscriptions.section.ts"

function memStorage(
  initial: Record<string, string> = {}
): KeyValueStore & { map: Map<string, string> } {
  const map = new Map(Object.entries(initial))
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value)
    },
  }
}

const pinsKey = (value: unknown) => ({
  [SUBSCRIPTIONS_STORAGE_KEY]: JSON.stringify(value),
})

it("is found by the loader and imports qn.subscribed.v1 as stored pins", () => {
  expect(LEGACY_SECTIONS).toContain(section)
  const storage = memStorage(
    pinsKey(["JP.YOJ..BHZ", "tw.nacb.--.bhe", "JP.YOJ.--.BHZ", "bad", 3])
  )
  expect(
    legacyImportOf(defaultConfigView(), LEGACY_SECTIONS, storage)
  ).toContainEqual({
    section: "subscriptions",
    data: { pinned: ["JP.YOJ.--.BHZ", "TW.NACB.--.BHE"], unpinned: [] },
  })
})

it("sends nothing for a missing or unreadable key, and an empty list for a broken one", () => {
  expect(section.collect(null)).toEqual({})
  expect(section.collect(memStorage())).toEqual({})
  expect(
    section.collect(memStorage({ [SUBSCRIPTIONS_STORAGE_KEY]: "{" }))
  ).toEqual({})
  // Written but not a list: the page read it as no pins.
  expect(section.collect(memStorage(pinsKey({ a: 1 })))).toEqual({
    pinned: [],
    unpinned: [],
  })
})

it("leaves out keys the engine would refuse, so the section is not refused whole", () => {
  expect(storedPin(" tw.nacb..bhz ")).toBe("TW.NACB.--.BHZ")
  expect(storedPin("IU.TATO.00.BH1")).toBe("IU.TATO.00.BH1")
  expect(storedPin("TW. ..BHZ")).toBeNull()
  expect(storedPin("TW.NACB.. ")).toBeNull()
  expect(storedPin("TW.NACB.BHZ")).toBeNull()
  expect(
    legacyPins(memStorage(pinsKey(["TW. ..BHZ", "TW.NACB..BHZ"])))
  ).toEqual(["TW.NACB.--.BHZ"])
})

it("is not imported again once the engine holds the section", () => {
  const view = {
    ...defaultConfigView(),
    legacy_pending: defaultConfigView().legacy_pending.filter(
      (s) => s !== "subscriptions"
    ),
  }
  const batch = legacyImportOf(
    view,
    LEGACY_SECTIONS,
    memStorage(pinsKey(["JP.YOJ..BHZ"]))
  )
  expect(batch.map((entry) => entry.section)).not.toContain("subscriptions")
})

it("reads and writes the old key as the page did", () => {
  const store = memStorage()
  expect(readSavedSubscriptions(store)).toBeNull()
  writeSavedSubscriptions(
    ["JP.YOJ.--.BHZ", "JP.YOJ..BHE", "JP.YOJ..BHZ", "bad"],
    store
  )
  expect(readSavedSubscriptions(store)).toEqual(["JP.YOJ..BHE", "JP.YOJ..BHZ"])
  writeSavedSubscriptions([], store)
  expect(readSavedSubscriptions(store)).toEqual([])
  expect(readSavedSubscriptions(null)).toBeNull()
})

const AVAILABLE: AvailableServerStation[] = [
  {
    net: "TW",
    sta: "NACB",
    name: "",
    lat: null,
    lon: null,
    channels: ["TW.NACB..BHE", "TW.NACB..BHN", "TW.NACB..BHZ"],
    subscribed: true,
  },
  {
    net: "JP",
    sta: "YOJ",
    name: "",
    lat: null,
    lon: null,
    channels: ["JP.YOJ..BHE", "JP.YOJ..BHN", "JP.YOJ..BHZ"],
    subscribed: false,
  },
  {
    net: "HK",
    sta: "HKPS",
    name: "",
    lat: null,
    lon: null,
    channels: [
      "HK.HKPS..BHE",
      "HK.HKPS..BHN",
      "HK.HKPS..BHZ",
      "HK.HKPS..HHZ",
      "HK.HKPS.00.BHE",
      "HK.HKPS.00.BHN",
      "HK.HKPS.00.BHZ",
    ],
    subscribed: false,
  },
]

it("infers the full instruments of rows whose stations nothing subscribes", () => {
  expect(
    inferSubscriptionsFromRows(
      [
        "TW.NACB..BHZ",
        "JP.YOJ..BHZ",
        "HK.HKPS..BHZ",
        "HK.HKPS.00.BHZ",
        "ES.OFFLINE.00.SNZ",
      ],
      AVAILABLE
    )
  ).toEqual([
    "HK.HKPS..BHE",
    "HK.HKPS..BHN",
    "HK.HKPS..BHZ",
    "HK.HKPS.00.BHE",
    "HK.HKPS.00.BHN",
    "HK.HKPS.00.BHZ",
    "JP.YOJ..BHE",
    "JP.YOJ..BHN",
    "JP.YOJ..BHZ",
  ])
  expect(inferSubscriptionsFromRows([], AVAILABLE)).toEqual([])
  expect(inferSubscriptionsFromRows(["JP.YOJ..BHZ"], [])).toEqual([])
})

const sourcesNotice = (availableStations: number): EngineNotice => ({
  type: "sources",
  sources: [
    {
      id: "src",
      name: "Source",
      protocol: "seedlink",
      endpoint: "127.0.0.1:1",
      phase: "connected",
      detail: "",
      channels: 3,
      streams: ["TW.NACB..BHZ"],
      available_stations: availableStations,
    },
  ],
})

/** A started hub on a mock engine that lists `AVAILABLE`. */
async function inferenceSetup(storage: KeyValueStore) {
  const engine = new MockEngine()
  const list = vi
    .spyOn(engine, "listAvailableStations")
    .mockResolvedValue(AVAILABLE)
  const hub = new NoticeHub(engine)
  const stop = connectRowInference(hub, () => storage)
  await hub.start()
  return { engine, list, stop }
}

const flush = () => new Promise((resolve) => setTimeout(resolve, 0))

it("matches the persisted rows once the server lists its stations, and the engine pins them", async () => {
  const storage = memStorage({
    [WORKSPACE_KEY]: JSON.stringify({
      rows: [
        { nslc: "TW.NACB..BHZ", kind: "wave" },
        { nslc: "JP.YOJ..BHZ", kind: "wave" },
      ],
    }),
  })
  const { engine, list, stop } = await inferenceSetup(storage)

  // Nothing before the server has listed its stations.
  engine.pushEvent(sourcesNotice(0))
  await flush()
  expect(list).not.toHaveBeenCalled()

  engine.pushEvent(sourcesNotice(3))
  await flush()
  const inferred = ["JP.YOJ..BHE", "JP.YOJ..BHN", "JP.YOJ..BHZ"]
  expect(engine.subscribeCalls).toEqual([inferred])
  expect(readSavedSubscriptions(storage)).toEqual(inferred)
  const view = await engine.config({ type: "get" })
  expect(view.subscriptions.pinned).toEqual([
    "JP.YOJ.--.BHE",
    "JP.YOJ.--.BHN",
    "JP.YOJ.--.BHZ",
  ])

  // Once per engine, and the written key stops a reloaded page too.
  engine.pushEvent(sourcesNotice(3))
  await flush()
  expect(list).toHaveBeenCalledTimes(1)
  stop()
  const again = await inferenceSetup(storage)
  again.engine.pushEvent(sourcesNotice(3))
  await flush()
  expect(again.list).not.toHaveBeenCalled()
  expect(again.engine.subscribeCalls).toEqual([])
  again.stop()
})

it("never runs for a page that kept its pins", async () => {
  const storage = memStorage(pinsKey([]))
  const { engine, list, stop } = await inferenceSetup(storage)
  engine.pushEvent(sourcesNotice(3))
  await flush()
  expect(list).not.toHaveBeenCalled()
  expect(engine.subscribeCalls).toEqual([])
  stop()
})

it("never infers from the default rows when no old rows were saved", async () => {
  const storage = memStorage()
  const { engine, list, stop } = await inferenceSetup(storage)
  engine.pushEvent(sourcesNotice(3))
  await flush()
  expect(list).not.toHaveBeenCalled()
  expect(engine.subscribeCalls).toEqual([])
  expect(readSavedSubscriptions(storage)).toBeNull()
  stop()
})

// Decision C7: the old keys go once every section that reads them is
// stored, but not while the inference still needs the rows, and never
// `qn.subscribed.v1` without the rows, which would run it again.
it("keeps its keys until the row inference has run", async () => {
  const rows = JSON.stringify({ rows: [{ nslc: "JP.YOJ..BHZ", kind: "wave" }] })
  const storage = memStorage({ [WORKSPACE_KEY]: rows })
  const stored = {
    ...defaultConfigView(),
    legacy_pending: [],
    store_durable: true,
  }
  expect(rowInferenceOwed(storage)).toBe(true)
  expect(section.settled?.(storage)).toBe(false)
  expect(importedKeysOf(stored, LEGACY_SECTIONS, storage)).not.toContain(
    WORKSPACE_KEY
  )

  const { engine, stop } = await inferenceSetup(storage)
  engine.pushEvent(sourcesNotice(3))
  await flush()
  expect(readSavedSubscriptions(storage)).toEqual([
    "JP.YOJ..BHE",
    "JP.YOJ..BHN",
    "JP.YOJ..BHZ",
  ])
  expect(rowInferenceOwed(storage)).toBe(false)
  expect(importedKeysOf(stored, LEGACY_SECTIONS, storage)).toEqual(
    expect.arrayContaining([WORKSPACE_KEY, SUBSCRIPTIONS_STORAGE_KEY])
  )
  stop()

  // Pins that were kept, or nothing at all, owe nothing.
  expect(rowInferenceOwed(memStorage(pinsKey([])))).toBe(false)
  expect(rowInferenceOwed(memStorage())).toBe(false)
  expect(rowInferenceOwed(null)).toBe(false)
})
