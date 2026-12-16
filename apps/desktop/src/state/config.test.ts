import { createElement } from "react"
import { renderToString } from "react-dom/server"
import { expect, it } from "vitest"

import {
  defaultConfigView,
  MockEngine,
  type ConfigView,
  type ResponseEpochEntry,
  type ResponseInventorySummary,
} from "@/engine/client.ts"
import type { SourceStatusView } from "@/engine/sources.ts"
import {
  attachConfigMirror,
  BOOT_CACHE_KEY,
  ConfigMirror,
  configActions,
  generalOf,
  mergeView,
  readBootCache,
  sourceRowsOf,
  useGeneral,
  useResponsesSummary,
  useSection,
  useSourceRows,
  writeBootCache,
  writeBootWorkspace,
  type SourceRows,
} from "./config.ts"
import { NoticeHub } from "./hub.ts"
import { readLegacyLook } from "./legacy/storage.ts"
import type { KeyValueStore } from "./workspace.ts"

class MemoryStorage implements KeyValueStore {
  readonly items = new Map<string, string>()
  getItem(key: string): string | null {
    return this.items.get(key) ?? null
  }
  setItem(key: string, value: string): void {
    this.items.set(key, value)
  }
}

/** A view as it arrives from the engine: every object new. */
function view(
  revision: number,
  sections: Partial<Record<string, number>>,
  patch: Partial<ConfigView> = {}
): ConfigView {
  return structuredClone({
    ...defaultConfigView(),
    revision,
    section_revisions: sections,
    legacy_pending: [],
    ...patch,
  })
}

function mirrorWith(storage: KeyValueStore | null = new MemoryStorage()) {
  const mirror = new ConfigMirror(() => storage)
  let calls = 0
  mirror.subscribe(() => {
    calls += 1
  })
  return { mirror, calls: () => calls }
}

it("takes the first view whatever its revision", () => {
  const { mirror } = mirrorWith()
  expect(mirror.getState().ready).toBe(false)
  mirror.receive({ type: "config", config: view(0, {}) })
  expect(mirror.getState().ready).toBe(true)
  expect(mirror.getState().view.revision).toBe(0)
})

it("ignores a view with a lower revision", () => {
  const storage = new MemoryStorage()
  const { mirror, calls } = mirrorWith(storage)
  const newer = view(
    5,
    { general: 5 },
    {
      general: { ...defaultConfigView().general, theme: "dark" },
    }
  )
  mirror.receive({ type: "config", config: newer })
  const held = mirror.getState()
  expect(calls()).toBe(1)

  mirror.receive({
    type: "config",
    config: view(
      3,
      { general: 3 },
      {
        general: { ...defaultConfigView().general, theme: "light" },
      }
    ),
  })
  expect(mirror.getState()).toBe(held)
  expect(mirror.getState().view.general.theme).toBe("dark")
  expect(calls()).toBe(1)
  expect(JSON.parse(storage.getItem(BOOT_CACHE_KEY) ?? "")).toMatchObject({
    revision: 5,
    general: { theme: "dark" },
  })

  // A gap in revisions is fine.
  mirror.receive({ type: "config", config: view(9, { general: 5 }) })
  expect(mirror.getState().view.revision).toBe(9)
})

it("keeps the object of every section whose revision did not change", () => {
  const { mirror, calls } = mirrorWith()
  const first = view(1, { general: 1, sources: 1, display: 1 })
  mirror.receive({ type: "config", config: first })
  const before = mirror.getState().view

  const display = { ...first.display, spectro_window_s: 8 }
  const second = view(2, { general: 1, sources: 1, display: 2 }, { display })
  mirror.receive({ type: "config", config: second })
  const after = mirror.getState().view

  expect(after.revision).toBe(2)
  expect(after.display).toEqual(display)
  expect(after.display).not.toBe(before.display)
  // The engine sent new objects for these; the mirror kept its own.
  for (const part of [
    "general",
    "time",
    "sources",
    "builtin_ids",
    "history_sources",
    "subscriptions",
    "stations",
    "monitor",
    "locate",
    "channel_prefs",
    "map",
    "keybindings",
    "legacy_pending",
    "read_only_sections",
    "limits",
  ] as const) {
    expect(after[part], part).toBe(before[part])
  }
  expect(calls()).toBe(2)

  // The same view again changes nothing and wakes nobody.
  const held = mirror.getState()
  mirror.receive({ type: "config", config: structuredClone(second) })
  expect(mirror.getState()).toBe(held)
  expect(calls()).toBe(2)
})

it("replaces a section that appears for the first time, and drops the workspace", () => {
  const prev = view(1, {})
  const next = view(
    2,
    { map: 2 },
    {
      map: { ...prev.map, base: "terrain" },
      workspace: { rows: [] },
    }
  )
  const merged = mergeView(prev, next)
  expect(merged.map.base).toBe("terrain")
  expect(merged.general).toBe(prev.general)
  expect("workspace" in merged).toBe(false)
  expect(mergeView(merged, structuredClone(next))).toBe(merged)
})

it("useSection reads one section of the mirror", () => {
  const { mirror } = mirrorWith()
  const Probe = () => String(useSection("display", mirror).spectro_window_s)
  expect(renderToString(createElement(Probe))).toBe("5")
  mirror.receive({
    type: "config",
    config: view(
      1,
      { display: 1 },
      {
        display: { ...defaultConfigView().display, spectro_window_s: 3 },
      }
    ),
  })
  expect(renderToString(createElement(Probe))).toBe("3")
})

function sourceStatus(id: string, phase: SourceStatusView["phase"]) {
  return {
    id,
    name: id,
    protocol: "seedlink",
    endpoint: `${id}:18000`,
    phase,
    detail: "",
    channels: 3,
  } satisfies SourceStatusView
}

it("useSourceRows joins the configured sources and the statuses by id", () => {
  const { mirror } = mirrorWith()
  const defaults = defaultConfigView().sources
  const [a, b] = defaults
  const c = { ...a, id: "custom", name: "Custom" }
  mirror.receive({
    type: "config",
    config: view(1, { sources: 1 }, { sources: [a, b, c] }),
  })
  const statusB = sourceStatus(b.id, "connected")
  const stray = sourceStatus("removed", "reconnecting")
  mirror.receive({ type: "sources", sources: [stray, statusB] })
  mirror.receive({
    type: "status",
    source: b.name,
    phase: "connected",
    detail: "ok",
  })

  let rows: SourceRows | null = null
  const Probe = () => {
    rows = useSourceRows(mirror)
    return null
  }
  renderToString(createElement(Probe))
  expect(rows).toEqual({
    rows: [
      { id: a.id, config: a, status: null },
      { id: b.id, config: b, status: statusB },
      { id: "custom", config: c, status: null },
      { id: "removed", config: null, status: stray },
    ],
    status: { source: b.name, phase: "connected", detail: "ok" },
  })
})

it("keeps the statuses and the overall status while they are equal", () => {
  const { mirror, calls } = mirrorWith()
  const statuses = [sourceStatus("a", "connected")]
  mirror.receive({ type: "sources", sources: statuses })
  mirror.receive({
    type: "status",
    source: "a",
    phase: "connected",
    detail: "",
  })
  const held = mirror.getState()
  mirror.receive({ type: "sources", sources: structuredClone(statuses) })
  mirror.receive({
    type: "status",
    source: "a",
    phase: "connected",
    detail: "",
  })
  expect(mirror.getState()).toBe(held)
  expect(calls()).toBe(2)
  expect(sourceRowsOf([], held.statuses, held.status).rows).toEqual([
    { id: "a", config: null, status: statuses[0] },
  ])
})

it("writes the boot cache from each view and keeps the cached workspace", () => {
  const storage = new MemoryStorage()
  const workspace = { rows: [{ nslc: "TW.NACB..BHZ", kind: "wave" }] }
  storage.setItem(
    BOOT_CACHE_KEY,
    JSON.stringify({ revision: 1, general: {}, workspace })
  )
  const { mirror } = mirrorWith(storage)
  mirror.receive({
    type: "config",
    config: view(
      4,
      { general: 4 },
      {
        general: {
          locale: "en",
          timezone: "utc",
          theme: "dark",
          run_in_background: false,
          hardware_acceleration: false,
        },
      }
    ),
  })
  expect(JSON.parse(storage.getItem(BOOT_CACHE_KEY) ?? "")).toEqual({
    revision: 4,
    general: { locale: "en", timezone: "utc", theme: "dark" },
    from_store: true,
    workspace,
  })

  // Without a cached workspace there is none; a broken cache is replaced.
  const fresh = new MemoryStorage()
  fresh.setItem(BOOT_CACHE_KEY, "{not json")
  writeBootCache(fresh, view(2, {}))
  expect(JSON.parse(fresh.getItem(BOOT_CACHE_KEY) ?? "")).toEqual({
    revision: 2,
    general: { locale: "zh-TW", timezone: "taipei", theme: "dark" },
    from_store: true,
  })
  expect(() => writeBootCache(null, view(2, {}))).not.toThrow()
})

it("follows the engine through the hub, and takes the replies of its actions", async () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const { mirror } = mirrorWith()
  const detach = attachConfigMirror(hub, mirror)
  await hub.start()

  // A change from another window arrives as a notice.
  await engine.config({
    type: "set",
    section: "map",
    patch: { base: "streets" },
  })
  expect(mirror.getState().view.map.base).toBe("streets")

  // The mock sends no notice for the workspace; the reply still counts.
  detach()
  const actions = configActions(engine, mirror)
  const reply = await actions.set("workspace", { live_span_s: 60 })
  expect(mirror.getState().view.revision).toBe(reply.revision)
  expect(mirror.getState().view.workspace).toBeUndefined()

  await actions.setChannelPrefs("tw.nacb..bhz", { spectro_window_s: 4 })
  expect(mirror.getState().view.channel_prefs).toEqual({
    "TW.NACB.--.BHZ": { spectro_window_s: 4 },
  })
  expect(engine.configCommands.at(-1)).toEqual({
    type: "channel_prefs_set",
    nslc: "tw.nacb..bhz",
    spectro_window_s: 4,
  })
})

function summary(epochs: number): ResponseInventorySummary {
  return {
    db_path: ":memory:",
    station_count: epochs,
    channel_count: epochs,
    epoch_count: epochs,
    formats: epochs > 0 ? ["stationxml"] : [],
    last_import: null,
  }
}

function epoch(sta: string): ResponseEpochEntry {
  return {
    net: "XQ",
    sta,
    loc: "00",
    cha: "HHZ",
    start_ms: 1_577_836_800_000,
    start: 1_577_836_800,
    end: null,
    format: "stationxml",
    source_file: `${sta}.xml`,
    stage_count: 1,
    sensitivity: 4.2e8,
    input_units: "M/S",
  }
}

it("keeps the newest responses summary, and a fetched one only fills the gap", () => {
  const { mirror, calls } = mirrorWith()
  expect(mirror.getState().responses).toBeNull()
  mirror.receiveResponses(summary(1), null)
  expect(mirror.getState().responses).toEqual({
    summary: summary(1),
    revision: null,
  })
  mirror.receive({ type: "responses", summary: summary(2), revision: 5 })
  expect(mirror.getState().responses?.summary.epoch_count).toBe(2)
  // Older, or fetched: dropped. The same again: no render.
  mirror.receive({ type: "responses", summary: summary(9), revision: 4 })
  mirror.receiveResponses(summary(9), null)
  const before = calls()
  mirror.receive({ type: "responses", summary: summary(2), revision: 5 })
  expect(calls()).toBe(before)
  expect(mirror.getState().responses).toEqual({
    summary: summary(2),
    revision: 5,
  })
  mirror.receive({ type: "responses", summary: summary(0), revision: 6 })
  expect(mirror.getState().responses?.summary.epoch_count).toBe(0)
})

it("useResponsesSummary follows the responses notices of every window", async () => {
  const engine = new MockEngine()
  const hub = new NoticeHub(engine)
  const { mirror } = mirrorWith()
  attachConfigMirror(hub, mirror)
  engine.publishResponses()
  await hub.start()
  const Probe = () =>
    String(useResponsesSummary(engine, mirror)?.epoch_count ?? "none")
  expect(renderToString(createElement(Probe))).toBe("0")

  // An import in another window, a delete, a clear: each one a notice.
  engine.addResponseEpochs([epoch("QNAA"), epoch("QNBB")], 2)
  expect(renderToString(createElement(Probe))).toBe("2")
  expect(mirror.getState().responses?.summary.last_import).toEqual({
    files_scanned: 2,
    added: 2,
    replaced: 0,
    errors: [],
  })
  await engine.deleteResponseEpoch("XQ", "QNAA", "00", "HHZ", 1_577_836_800_000)
  expect(renderToString(createElement(Probe))).toBe("1")
  expect((await engine.queryResponses("qnbb")).map((e) => e.sta)).toEqual([
    "QNBB",
  ])
  await engine.clearResponses()
  expect(renderToString(createElement(Probe))).toBe("0")
  expect(mirror.getState().responses?.summary.last_import).toBeNull()
})

it("reads the boot cache field by field; a broken one is no cache", () => {
  const storage = new MemoryStorage()
  expect(readBootCache(storage)).toBeNull()
  expect(readBootCache(null)).toBeNull()
  storage.setItem(BOOT_CACHE_KEY, "{not json")
  expect(readBootCache(storage)).toBeNull()
  storage.setItem(
    BOOT_CACHE_KEY,
    JSON.stringify({
      revision: 7,
      general: { locale: "ja", timezone: "mars", theme: "light" },
      from_store: true,
      workspace: { rows: [] },
    })
  )
  expect(readBootCache(storage)).toEqual({
    revision: 7,
    general: { locale: "ja", timezone: "taipei", theme: "light" },
    from_store: true,
    workspace: { rows: [] },
  })
  storage.setItem(
    BOOT_CACHE_KEY,
    JSON.stringify({ general: "dark", from_store: true })
  )
  expect(readBootCache(storage)).toEqual({
    revision: 0,
    general: { locale: "zh-TW", timezone: "taipei", theme: "dark" },
    from_store: true,
  })
})

it("a cache from before the store owned general gives the old keys' look, as the import will store it", () => {
  // P8a-P17 wrote the cache while `general` waited for its import: its
  // theme was the store's default of the day, not the user's.
  const storage = new MemoryStorage()
  storage.setItem(
    BOOT_CACHE_KEY,
    JSON.stringify({
      revision: 9,
      general: { locale: "zh-TW", timezone: "taipei", theme: "system" },
    })
  )
  expect(readBootCache(storage)).toEqual({
    revision: 9,
    general: { locale: "zh-TW", timezone: "taipei", theme: "dark" },
  })
  storage.setItem("theme", "light")
  storage.setItem("locale", "ja")
  storage.setItem("timezone", "utc")
  expect(readBootCache(storage)?.general).toEqual({
    locale: "ja",
    timezone: "utc",
    theme: "light",
  })
  expect(readLegacyLook(storage)).toEqual(readBootCache(storage)?.general)
  const { mirror } = mirrorWith(storage)
  expect(mirror.bootGeneral).toMatchObject({ theme: "light", locale: "ja" })

  // No cache at all: the old keys too; none of them: the store's defaults.
  const bare = new MemoryStorage()
  bare.setItem("theme", "light")
  expect(mirrorWith(bare).mirror.bootGeneral.theme).toBe("light")
  expect(mirrorWith(new MemoryStorage()).mirror.bootGeneral).toEqual(
    defaultConfigView().general
  )

  // While the engine's `general` waits for the import, the page keeps the
  // first frame's look rather than the defaults the view holds.
  const Probe = () => useGeneral(mirror).theme
  mirror.receive({
    type: "config",
    config: view(10, {}, { legacy_pending: ["general"] }),
  })
  expect(renderToString(createElement(Probe))).toBe("light")
  mirror.receive({
    type: "config",
    config: view(
      11,
      { general: 11 },
      {
        general: { ...defaultConfigView().general, theme: "light" },
      }
    ),
  })
  expect(renderToString(createElement(Probe))).toBe("light")
  expect(readBootCache(storage)).toMatchObject({
    from_store: true,
    general: { theme: "light" },
  })
})

it("draws the first frame with the boot cache, then with the engine's view", () => {
  const storage = new MemoryStorage()
  storage.setItem(
    BOOT_CACHE_KEY,
    JSON.stringify({
      revision: 3,
      general: { locale: "en", timezone: "utc", theme: "dark" },
      from_store: true,
    })
  )
  const { mirror } = mirrorWith(storage)
  const Probe = () => {
    const { locale, timezone, theme } = useGeneral(mirror)
    return `${locale} ${timezone} ${theme}`
  }
  // Before any notice: the cached look over the store's defaults.
  expect(mirror.getState().ready).toBe(false)
  expect(renderToString(createElement(Probe))).toBe("en utc dark")
  expect(generalOf(mirror.getState(), mirror.bootGeneral)).toMatchObject({
    run_in_background: true,
    hardware_acceleration: true,
  })
  expect(generalOf(mirror.getState(), mirror.bootGeneral)).toBe(
    mirror.bootGeneral
  )

  // The engine's view wins, whatever its revision.
  mirror.receive({
    type: "config",
    config: view(
      1,
      { general: 1 },
      {
        general: {
          ...defaultConfigView().general,
          locale: "ja",
          theme: "light",
        },
      }
    ),
  })
  expect(renderToString(createElement(Probe))).toBe("ja taipei light")
  expect(readBootCache(storage)?.general).toEqual({
    locale: "ja",
    timezone: "taipei",
    theme: "light",
  })

  // Without a cache, the store's defaults.
  const { mirror: fresh } = mirrorWith(new MemoryStorage())
  expect(fresh.boot).toBeNull()
  expect(fresh.bootGeneral).toEqual(defaultConfigView().general)
})

it("a set{general} from one window changes the theme and locale another window sees", async () => {
  const engine = new MockEngine()
  // As the first window's legacy import leaves it: `general` is the store's.
  await engine.config({
    type: "import_legacy",
    sections: [{ section: "general", data: {} }],
  })
  engine.publishConfig()
  const windows = [new NoticeHub(engine), new NoticeHub(engine)].map((hub) => {
    const mirror = new ConfigMirror(() => new MemoryStorage())
    attachConfigMirror(hub, mirror)
    return { hub, mirror }
  })
  await Promise.all(windows.map(({ hub }) => hub.start()))
  const [main, other] = windows as [
    (typeof windows)[number],
    (typeof windows)[number],
  ]
  const Probe = () => {
    const { locale, theme } = useGeneral(other.mirror)
    return `${locale} ${theme}`
  }
  expect(renderToString(createElement(Probe))).toBe("zh-TW dark")

  await configActions(engine, main.mirror).set("general", {
    theme: "light",
    locale: "en",
  })
  expect(renderToString(createElement(Probe))).toBe("en light")
  expect(other.mirror.getState().view.general).toEqual(
    main.mirror.getState().view.general
  )
  expect(other.mirror.getState().view.general).toMatchObject({
    theme: "light",
    locale: "en",
    timezone: "taipei",
  })
})

it("the boot cache keeps the user's general, not the defaults of a section still waiting", () => {
  const storage = new MemoryStorage()
  const cached = {
    revision: 2,
    general: { locale: "en", timezone: "utc", theme: "dark" },
    from_store: true,
  }
  storage.setItem(BOOT_CACHE_KEY, JSON.stringify(cached))
  writeBootCache(storage, view(5, {}, { legacy_pending: ["general"] }))
  expect(JSON.parse(storage.getItem(BOOT_CACHE_KEY) ?? "")).toEqual(cached)

  // The main window's workspace goes next to it, and a later view keeps it.
  writeBootWorkspace(storage, { rows: [] }, view(6, {}))
  expect(readBootCache(storage)).toEqual({ ...cached, workspace: { rows: [] } })
  writeBootCache(storage, view(7, {}))
  expect(readBootCache(storage)).toEqual({
    revision: 7,
    general: { locale: "zh-TW", timezone: "taipei", theme: "dark" },
    from_store: true,
    workspace: { rows: [] },
  })
  // With no cache yet, the view fills the rest.
  const fresh = new MemoryStorage()
  writeBootWorkspace(fresh, { live_span_s: 60 }, view(4, {}))
  expect(readBootCache(fresh)).toEqual({
    revision: 4,
    general: { locale: "zh-TW", timezone: "taipei", theme: "dark" },
    from_store: true,
    workspace: { live_span_s: 60 },
  })
  // While `general` waits, the old keys fill it, unmarked.
  const waiting = new MemoryStorage()
  waiting.setItem("theme", "light")
  writeBootWorkspace(
    waiting,
    { live_span_s: 60 },
    view(4, {}, { legacy_pending: ["general"] })
  )
  expect(readBootCache(waiting)).toEqual({
    revision: 4,
    general: { locale: "zh-TW", timezone: "taipei", theme: "light" },
    workspace: { live_span_s: 60 },
  })
})
