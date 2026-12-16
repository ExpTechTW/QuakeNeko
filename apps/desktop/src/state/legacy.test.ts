import { beforeEach, expect, it, vi } from "vitest"

import {
  defaultConfigView,
  MockEngine,
  type ConfigCommand,
  type ConfigView,
  type SectionName,
} from "@/engine/client.ts"
import { reportToEngine } from "@/engine/report.ts"
import { ConfigMirror } from "./config.ts"
import { NoticeHub } from "./hub.ts"
import {
  connectLegacyImport,
  dropImportedKeys,
  importedKeysOf,
  LEGACY_SECTIONS,
  legacyImportOf,
  legacySectionsOf,
  type LegacySection,
} from "./legacy/index.ts"
import type { LegacyStore } from "./legacy/storage.ts"
import type { KeyValueStore } from "./workspace.ts"

vi.mock("@/engine/report.ts", () => ({ reportToEngine: vi.fn() }))

beforeEach(() => {
  vi.mocked(reportToEngine).mockClear()
})

const storage: LegacyStore = {
  getItem: (key) => (key === "ntp.server" ? "ntp.example.org" : null),
  setItem: () => {},
  removeItem: () => {},
}

/** A storage over a map, with the keys `removeItem` was called for. */
function memStorage(initial: Record<string, string>) {
  const map = new Map(Object.entries(initial))
  const removed: string[] = []
  const store: LegacyStore = {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value)
    },
    removeItem: (key) => {
      removed.push(key)
      map.delete(key)
    },
  }
  return { store, map, removed }
}

/** A section file that reads `keys` (the first one for its value), and counts its reads. */
function fakeSection(
  section: SectionName,
  key = `legacy.${section}`,
  ...more: string[]
) {
  const reads: (KeyValueStore | null)[] = []
  const entry: LegacySection = {
    section,
    keys: [key, ...more],
    collect: (from) => {
      reads.push(from)
      return { value: from?.getItem(key) ?? null }
    },
  }
  return { entry, reads }
}

/** A view of a store on disk that waits for `sections`. */
function pending(...sections: SectionName[]): ConfigView {
  return {
    ...defaultConfigView(),
    revision: 1,
    legacy_pending: sections,
    store_durable: true,
  }
}

const flushMicrotasks = () => new Promise((resolve) => setTimeout(resolve, 0))

const imports = (engine: MockEngine) =>
  engine.configCommands.filter(
    (cmd): cmd is Extract<ConfigCommand, { type: "import_legacy" }> =>
      cmd.type === "import_legacy"
  )

it("loads the default export of every section module, in path order", () => {
  const time = fakeSection("time").entry
  const sources = fakeSection("sources").entry
  expect(
    legacySectionsOf({
      "./time.section.ts": { default: time },
      "./sources.section.ts": { default: sources },
    })
  ).toEqual([sources, time])
  expect(legacySectionsOf({})).toEqual([])
})

it("refuses a module without a section, and two files for one section", () => {
  expect(() =>
    legacySectionsOf({
      "./broken.section.ts": { default: { section: "time" } },
    })
  ).toThrow("./broken.section.ts")
  // A section must say which keys it reads.
  const { keys: _keys, ...keyless } = fakeSection("time").entry
  expect(() =>
    legacySectionsOf({ "./keyless.section.ts": { default: keyless } })
  ).toThrow("./keyless.section.ts")
  expect(() => legacySectionsOf({ "./empty.section.ts": {} })).toThrow(
    "./empty.section.ts"
  )
  const time = fakeSection("time").entry
  expect(() =>
    legacySectionsOf({
      "./a.section.ts": { default: time },
      "./b.section.ts": { default: { ...time } },
    })
  ).toThrow('a second file for "time"')
})

it("finds this build's section files with the glob", () => {
  for (const entry of LEGACY_SECTIONS) {
    expect(defaultConfigView().legacy_pending).toContain(entry.section)
  }
})

it("collects only the pending sections it knows", () => {
  const time = fakeSection("time", "ntp.server")
  const map = fakeSection("map")
  expect(
    legacyImportOf(pending("sources", "time"), [time.entry, map.entry], storage)
  ).toEqual([{ section: "time", data: { value: "ntp.example.org" } }])
  expect(time.reads).toEqual([storage])
  expect(map.reads).toEqual([])
  expect(legacyImportOf(pending(), [time.entry], storage)).toEqual([])
})

it("sends one import on the first config that waits for a known section", async () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const time = fakeSection("time", "ntp.server")
  const stop = connectLegacyImport(
    hub,
    [time.entry],
    () => storage,
    new ConfigMirror(() => null)
  )
  void hub.start()

  engine.pushEvent({ type: "config", config: pending("sources") })
  expect(imports(engine)).toEqual([])

  engine.pushEvent({ type: "config", config: pending("sources", "time") })
  engine.pushEvent({ type: "config", config: pending("sources", "time") })
  await Promise.resolve()
  expect(imports(engine)).toEqual([
    {
      type: "import_legacy",
      sections: [{ section: "time", data: { value: "ntp.example.org" } }],
    },
  ])

  // A listener added later on the same engine does not send it again.
  stop()
  connectLegacyImport(hub, [time.entry], () => storage)
  engine.pushEvent({ type: "config", config: pending("time") })
  expect(imports(engine)).toHaveLength(1)
})

it("sends nothing without section files", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  connectLegacyImport(hub, [], () => storage)
  void hub.start()
  engine.pushEvent({ type: "config", config: pending("sources", "time") })
  expect(engine.configCommands).toEqual([])
})

it("tries a failed import again on the next config", async () => {
  const engine = new MockEngine()
  const config = vi
    .spyOn(engine, "config")
    .mockRejectedValueOnce(new Error("store busy"))
  const hub = new NoticeHub(engine)
  connectLegacyImport(
    hub,
    [fakeSection("time").entry],
    () => storage,
    new ConfigMirror(() => null)
  )
  void hub.start()
  engine.pushEvent({ type: "config", config: pending("time") })
  await vi.waitFor(() => expect(reportToEngine).toHaveBeenCalledTimes(1))
  expect(vi.mocked(reportToEngine).mock.calls[0]?.[1]).toContain("store busy")

  engine.pushEvent({ type: "config", config: pending("time") })
  expect(config).toHaveBeenCalledTimes(2)
})

// Decision C7 (docs/STATE.md P21): the page deletes a section's keys once
// the engine says it stored the section, never before.

it("frees the keys of each group of sections that share none with a pending one", () => {
  const time = fakeSection("time", "ntp.server").entry
  const map = fakeSection("map", "qn.workspace.v2").entry
  const general = fakeSection("general", "theme", "qn.workspace.v2").entry
  const sections = [time, map, general]
  expect(importedKeysOf(pending(), sections, storage)).toEqual([
    "ntp.server",
    "qn.workspace.v2",
    "theme",
  ])
  // `map` waits: `general` shares its key, so neither group member goes.
  expect(importedKeysOf(pending("map"), sections, storage)).toEqual([
    "ntp.server",
  ])
  expect(importedKeysOf(pending("time"), sections, storage)).toEqual([
    "qn.workspace.v2",
    "theme",
  ])
  // A section that still needs its keys holds its whole group.
  const unsettled: LegacySection = { ...general, settled: () => false }
  expect(importedKeysOf(pending(), [time, map, unsettled], storage)).toEqual([
    "ntp.server",
  ])
})

it("deletes only freed keys the storage holds, and never qn.boot.v1", () => {
  const { store, map, removed } = memStorage({
    "ntp.server": "ntp.example.org",
    "qn.boot.v1": "{}",
    "legacy.map": "kept",
  })
  const sections = [
    fakeSection("time", "ntp.server").entry,
    fakeSection("map").entry,
    fakeSection("sources").entry,
  ]
  expect(dropImportedKeys(pending("map"), sections, store)).toEqual([
    "ntp.server",
  ])
  // `legacy.sources` was freed too, but the storage never held it.
  expect(removed).toEqual(["ntp.server"])
  expect([...map.keys()].sort()).toEqual(["legacy.map", "qn.boot.v1"])
  expect(dropImportedKeys(pending(), sections, null)).toEqual([])
  // A storage that refuses keeps the key for the next view.
  const blocked: LegacyStore = {
    getItem: () => "x",
    setItem: () => {},
    removeItem: () => {
      throw new Error("blocked")
    },
  }
  expect(dropImportedKeys(pending(), sections, blocked)).toEqual([])
})

it("deletes the keys once the engine has stored the import", async () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const { store, map } = memStorage({
    "ntp.server": "ntp.example.org",
    "legacy.map": "{}",
  })
  // What the storage held when the import went out.
  const held: number[] = []
  const send = engine.config.bind(engine)
  vi.spyOn(engine, "config").mockImplementation((cmd) => {
    held.push(map.size)
    return send(cmd)
  })
  connectLegacyImport(
    hub,
    [fakeSection("time", "ntp.server").entry, fakeSection("map").entry],
    () => store,
    new ConfigMirror(() => null)
  )
  void hub.start()
  engine.pushEvent({ type: "config", config: pending("time", "map") })
  await vi.waitFor(() => expect(map.size).toBe(0))
  expect(imports(engine)).toHaveLength(1)
  expect(held).toEqual([2])
})

it("keeps the keys when the import fails, and deletes them after a retry", async () => {
  const engine = new MockEngine()
  const config = vi
    .spyOn(engine, "config")
    .mockRejectedValueOnce(new Error("store busy"))
  const hub = new NoticeHub(engine)
  const { store, map } = memStorage({ "ntp.server": "ntp.example.org" })
  connectLegacyImport(
    hub,
    [fakeSection("time", "ntp.server").entry],
    () => store,
    new ConfigMirror(() => null)
  )
  void hub.start()
  engine.pushEvent({ type: "config", config: pending("time") })
  await vi.waitFor(() => expect(reportToEngine).toHaveBeenCalledTimes(1))
  expect(map.get("ntp.server")).toBe("ntp.example.org")

  engine.pushEvent({ type: "config", config: pending("time") })
  await vi.waitFor(() => expect(map.has("ntp.server")).toBe(false))
  expect(config).toHaveBeenCalledTimes(2)
})

// An in-memory store (the check modes, or a quakeneko.db that failed to
// open) loses the import at exit: the next start must find the keys.
it("keeps every key while the store is in memory, though the import succeeds", async () => {
  const sections = [
    fakeSection("time", "ntp.server").entry,
    fakeSection("map").entry,
  ]
  const memory = { ...pending(), store_durable: false }
  expect(importedKeysOf(memory, sections, null)).toEqual([])

  const engine = new MockEngine()
  engine.setStoreDurable(false)
  const hub = new NoticeHub(engine)
  const { store, map, removed } = memStorage({
    "ntp.server": "ntp.example.org",
    "legacy.map": "{}",
  })
  connectLegacyImport(hub, sections, () => store, new ConfigMirror(() => null))
  void hub.start()
  engine.pushEvent({
    type: "config",
    config: { ...pending("time", "map"), store_durable: false },
  })
  await vi.waitFor(() => expect(imports(engine)).toHaveLength(1))
  const stored = await engine.config({ type: "get" })
  expect(stored.store_durable).toBe(false)
  expect(stored.legacy_pending).not.toContain("time")
  expect(stored.legacy_pending).not.toContain("map")
  engine.pushEvent({ type: "config", config: stored })
  await flushMicrotasks()
  expect(removed).toEqual([])
  expect(map.size).toBe(2)

  // The same keys go once a store on disk holds the sections.
  engine.pushEvent({ type: "config", config: pending() })
  expect(removed.sort()).toEqual(["legacy.map", "ntp.server"])
  expect(map.size).toBe(0)
})

it("deletes the keys of a section another window imported, without importing", () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const { store, map } = memStorage({ "ntp.server": "ntp.example.org" })
  connectLegacyImport(
    hub,
    [fakeSection("time", "ntp.server").entry],
    () => store,
    new ConfigMirror(() => null)
  )
  void hub.start()
  engine.pushEvent({ type: "config", config: pending("sources") })
  expect(map.size).toBe(0)
  expect(imports(engine)).toEqual([])
})

it("names every old key in this build's sections, and qn.boot.v1 in none", () => {
  const keys = importedKeysOf(pending(), LEGACY_SECTIONS, null)
  expect(keys).toEqual(
    [
      "locale",
      "ntp.server",
      "qn.history.pickerMode.v2",
      "qn.history.selection.v1",
      "qn.keybindings.v1",
      "qn.monitor.v1",
      "qn.monitor.v2",
      "qn.monitor.v3",
      "qn.monitor.v4",
      "qn.sources.v1",
      "qn.subscribed.v1",
      "qn.workspace.v2",
      "theme",
      "timezone",
    ].sort()
  )
  // Seven sections read qn.workspace.v2: it goes when the last one is stored.
  const readers = LEGACY_SECTIONS.filter((entry) =>
    entry.keys.includes("qn.workspace.v2")
  ).map((entry) => entry.section)
  expect(readers.sort()).toEqual(
    [
      "channel_prefs",
      "display",
      "general",
      "locate",
      "map",
      "subscriptions",
      "workspace",
    ].sort()
  )
  for (const section of readers) {
    expect(
      importedKeysOf(pending(section), LEGACY_SECTIONS, null)
    ).not.toContain("qn.workspace.v2")
  }
})
