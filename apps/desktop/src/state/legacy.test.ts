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
  LEGACY_SECTIONS,
  legacyImportOf,
  legacySectionsOf,
  type LegacySection,
} from "./legacy/index.ts"
import type { KeyValueStore } from "./workspace.ts"

vi.mock("@/engine/report.ts", () => ({ reportToEngine: vi.fn() }))

beforeEach(() => {
  vi.mocked(reportToEngine).mockClear()
})

const storage: KeyValueStore = {
  getItem: (key) => (key === "ntp.server" ? "ntp.example.org" : null),
  setItem: () => {},
}

/** A section file that reads one key, and counts its reads. */
function fakeSection(section: SectionName, key = `legacy.${section}`) {
  const reads: (KeyValueStore | null)[] = []
  const entry: LegacySection = {
    section,
    collect: (from) => {
      reads.push(from)
      return { value: from?.getItem(key) ?? null }
    },
  }
  return { entry, reads }
}

function pending(...sections: SectionName[]): ConfigView {
  return { ...defaultConfigView(), revision: 1, legacy_pending: sections }
}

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
