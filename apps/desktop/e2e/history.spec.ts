import { expect, test, type Page } from "@playwright/test"

import {
  BUILTIN_SOURCES,
  type HistoryView,
  type MockEngine,
} from "../src/engine/client.ts"
import type { DataSourceConfig } from "../src/engine/sources.ts"
import { seedStore } from "./helpers-prefs.ts"
import {
  blockExternal,
  FIXTURE_NOW,
  pushNotice,
  TAIPEI,
  viewportWindow,
} from "./helpers-shell.ts"

// The manual window's history fetch (撈取歷史). docs/DESIGN.md principle 7:
// only true state. When a fetch finishes, every selected station that got no
// samples, and every station loaded from another source, is reported next to
// "歷史波形 · N 頻道", with station → source → reason in a popover.
//
// The engine owns the history choices (docs/STATE.md P13): it lists the
// archives (decision C1), keeps the station selection and picker mode for
// every manual window (decision C2, the `stations` section), and resolves
// the endpoints and fallbacks of a fetch, which names archives by id.

// The built-ins as the engine's store keeps them (docs/STATE.md P9).
const [DEFAULT_TAIWAN_SOURCE, DEFAULT_EXPTECH_SOURCE] = BUILTIN_SOURCES.map(
  ({ streams: _streams, ...source }): DataSourceConfig => source
) as [DataSourceConfig, DataSourceConfig]

const BACKUP: DataSourceConfig = {
  id: "backup",
  name: "Backup",
  protocol: "fdsn",
  enabled: true,
  auto_connect: false,
  endpoint: "https://fdsn.backup.example",
  fdsn: "",
  discover_taiwan: false,
  filter: "",
  poll_secs: 10,
  use_seedlink: false,
  use_fdsn: true,
}

// The stored history selection (the `stations` section). ExpTech is
// disabled below: its key stays, but is neither listed, counted nor fetched.
const SELECTION = [
  "earthscope-tw-fdsn|TW.NACB",
  "exptech-studio-fdsn|TW.SSLB",
  "backup|TW.YULB",
]

/**
 * Opens a manual window on a store an earlier session left: ExpTech
 * disabled and first, the backup archive last, and the selection above.
 */
async function openHistory(
  page: Page,
  pickerMode: "map" | "list" = "map"
): Promise<void> {
  await blockExternal(page)
  await seedStore(page, {
    config: [
      {
        type: "source_upsert",
        source: { ...DEFAULT_EXPTECH_SOURCE, enabled: false },
      },
      {
        type: "source_move",
        id: DEFAULT_EXPTECH_SOURCE.id,
        before: DEFAULT_TAIWAN_SOURCE.id,
      },
      { type: "source_upsert", source: BACKUP },
      {
        type: "set",
        section: "stations",
        patch: { history_selection: SELECTION, picker_mode: pickerMode },
      },
    ],
  })
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?mode=manual&locale=zh-TW&theme=dark")
  await expect(page.locator("[data-history-fetch]")).toBeVisible({
    timeout: 15_000,
  })
  await expect(page.locator("[data-clock=utc]")).not.toContainText("—", {
    timeout: 15_000,
  })
}

const T0 = FIXTURE_NOW - 3600
const T1 = FIXTURE_NOW - 600

function readyView(extra: Partial<HistoryView> = {}): HistoryView {
  return {
    state: "ready",
    t0: T0,
    t1: T1,
    channels: ["BHE", "BHN", "BHZ"].map((cha) => ({
      net: "TW",
      sta: "NACB",
      loc: "",
      cha,
    })),
    traces: 3,
    error: null,
    progress: null,
    report: {
      requested: 3,
      loaded: 2,
      via_fallback: 1,
      missing: 1,
      stations: [
        {
          station: { net: "TW", sta: "NACB" },
          attempts: [
            {
              source_id: "earthscope-tw-fdsn",
              source_name: "EarthScope (FDSN)",
              outcome: "http",
              status: 500,
              detail: "Internal error",
            },
            {
              source_id: "backup",
              source_name: "Backup (FDSN)",
              outcome: "ok",
              status: null,
              detail: "",
            },
          ],
          loaded_from: "Backup (FDSN)",
        },
        {
          station: { net: "TW", sta: "YULB" },
          attempts: [
            {
              source_id: "backup",
              source_name: "Backup (FDSN)",
              outcome: "no_data",
              status: 204,
              detail: "",
            },
            {
              source_id: "earthscope-tw-fdsn",
              source_name: "EarthScope (FDSN)",
              outcome: "timeout",
              status: null,
              detail: "transport error: timeout: global",
            },
          ],
          loaded_from: null,
        },
      ],
    },
    ...extra,
  }
}

/** Every `set{stations}` patch sent, in order. */
function stationSets(page: Page): Promise<Record<string, unknown>[]> {
  return page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).configCommands.flatMap((cmd) =>
      cmd.type === "set" && cmd.section === "stations" ? [cmd.patch] : []
    )
  )
}

test("a fetch names each archive by source id; the engine resolves the rest", async ({
  page,
}) => {
  await openHistory(page)
  // History reads the engine's lists; the page sends nothing for them.
  expect(await stationSets(page)).toEqual([])
  // The catalogue's "pick this time" hook sets the window (and opens the
  // station picker, closed again here).
  await page.evaluate(
    ({ t0, t1 }) =>
      window.dispatchEvent(
        new CustomEvent("qn:history-pick-time", { detail: { t0, t1 } })
      ),
    { t0: T0, t1: T1 }
  )
  await expect(page.locator("[data-history-stations-popover]")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.locator("[data-history-stations-popover]")).toBeHidden()
  // D12: the key of the disabled source is not counted.
  await expect(page.locator("[data-history-stations-trigger]")).toHaveText(
    "測站 · 2 站"
  )
  await page.locator("[data-history-fetch]").click()
  const fetches = await page.evaluate(
    () => (window.__QN_ENGINE as MockEngine).historyFetches
  )
  expect(fetches).toHaveLength(1)
  // Source ids and channels only: no endpoint, filter or fallback list.
  expect(fetches[0].targets).toEqual([
    { source_id: "earthscope-tw-fdsn", channels: ["TW.NACB.*.*"] },
    { source_id: "backup", channels: ["TW.YULB.*.*"] },
  ])
})

const STATION = (sta: string, lat: number) => ({
  id: { net: "TW", sta },
  name: sta,
  lat,
  lon: 121.3,
  channels: [{ loc: "", cha: "BHZ" }],
})

test("a history query takes at most three actions from opening the review desk", async ({
  page,
}) => {
  // A first session: no station chosen yet; the list picker.
  await blockExternal(page)
  await seedStore(page, {
    config: [
      {
        type: "set",
        section: "stations",
        patch: { history_selection: [], picker_mode: "list" },
      },
    ],
  })
  await page.setViewportSize({ width: 1280, height: 800 })
  await page.goto("/harness.html?mode=manual&locale=zh-TW&theme=dark")
  // The desk opens on 資料, with the query in it.
  await expect(
    page.locator("[data-left-panel] [data-tab=data]")
  ).toHaveAttribute("aria-selected", "true", { timeout: 15_000 })
  await expect(page.locator("[data-history-fetch]")).toBeDisabled()
  // The archive has NACB in the window (the mock finds none by itself).
  await page.evaluate(
    (station) => {
      const engine = window.__QN_ENGINE as MockEngine
      const probe = engine.probeHistoryRegion.bind(engine)
      engine.probeHistoryRegion = async (params) =>
        (await probe(params)).map((catalog) =>
          catalog.id === "earthscope-tw-fdsn"
            ? { ...catalog, stations: [station] }
            : catalog
        )
    },
    STATION("NACB", 24.08)
  )

  let actions = 0
  const act = async (step: () => Promise<void>) => {
    actions += 1
    await step()
  }
  // 1. 選擇測站; 2. NACB; 3. 撈取歷史 (the last quarter hour, as it opens).
  await act(() => page.locator("[data-history-stations-trigger]").click())
  const item = page.locator(
    '[data-history-stations-popover] [data-history-station-item="earthscope-tw-fdsn|TW.NACB"] input'
  )
  await act(() => item.check())
  await expect(page.locator("[data-history-stations-trigger]")).toHaveText(
    "測站 · 1 站"
  )
  await act(() => page.locator("[data-history-fetch]").click())
  expect(actions).toBeLessThanOrEqual(3)

  const fetches = await page.evaluate(
    () => (window.__QN_ENGINE as MockEngine).historyFetches
  )
  expect(fetches).toHaveLength(1)
  expect(fetches[0]?.targets).toEqual([
    { source_id: "earthscope-tw-fdsn", channels: ["TW.NACB..BHZ"] },
  ])
  // The top bar's scope chip names the query.
  const chip = page.locator("header [data-scope-chip]")
  await expect(chip).toHaveAttribute("data-scope-kind", "query")
  await expect(chip.locator("[data-scope-label]")).toContainText(
    "歷史查詢 · 1 站 · "
  )
})

test("the station selection and picker mode are the engine's, for every manual window", async ({
  page,
}) => {
  await openHistory(page, "list")
  // The backup archive has two stations in the window.
  await page.evaluate(
    (stations) => {
      const engine = window.__QN_ENGINE as MockEngine
      const probe = engine.probeHistoryRegion.bind(engine)
      engine.probeHistoryRegion = async (params) =>
        (await probe(params)).map((catalog) =>
          catalog.id === "backup" ? { ...catalog, stations } : catalog
        )
    },
    [STATION("YULB", 23.39), STATION("HUAL", 23.98)]
  )
  await pickTime(page, T0, T1)
  const popover = page.locator("[data-history-stations-popover]")
  const trigger = page.locator("[data-history-stations-trigger]")
  await expect(popover).toHaveAttribute("data-picker-mode", "list")

  // C1 (D11): the disabled ExpTech source is not listed.
  await expect(popover.locator("[data-history-source-group]")).toHaveCount(2)
  expect(
    await popover
      .locator("[data-history-source-group]")
      .evaluateAll((groups) =>
        groups.map((g) => g.getAttribute("data-history-source-group"))
      )
  ).toEqual(["earthscope-tw-fdsn", "backup"])

  // Each change sends the whole selection to the engine, which echoes it.
  const yulb = popover.locator(
    '[data-history-station-item="backup|TW.YULB"] input'
  )
  const hual = popover.locator(
    '[data-history-station-item="backup|TW.HUAL"] input'
  )
  await expect(yulb).toBeChecked()
  await hual.check()
  await expect
    .poll(() => stationSets(page))
    .toEqual([{ history_selection: [...SELECTION, "backup|TW.HUAL"] }])
  await expect(trigger).toHaveText("測站 · 3 站")
  await yulb.uncheck()
  await expect
    .poll(async () => (await stationSets(page)).at(-1))
    .toEqual({
      history_selection: [
        "earthscope-tw-fdsn|TW.NACB",
        "exptech-studio-fdsn|TW.SSLB",
        "backup|TW.HUAL",
      ],
    })
  await expect(trigger).toHaveText("測站 · 2 站")

  // C2: a change from another manual window shows here at once.
  await page.evaluate(() =>
    (window.__QN_ENGINE as MockEngine).config({
      type: "set",
      section: "stations",
      patch: { history_selection: ["backup|TW.YULB"] },
    })
  )
  await expect(yulb).toBeChecked()
  await expect(hual).not.toBeChecked()
  await expect(trigger).toHaveText("測站 · 1 站")

  // The picker mode is part of the section too.
  const sent = (await stationSets(page)).length
  await popover.locator('[data-history-picker-mode="map"]').click()
  await expect
    .poll(async () => (await stationSets(page)).slice(sent))
    .toEqual([{ picker_mode: "map" }])
  await expect(popover).toHaveAttribute("data-picker-mode", "map")
})

test("the fallback stage shows while other sources are tried", async ({
  page,
}) => {
  await openHistory(page)
  await pushNotice(page, {
    type: "history",
    history: {
      state: "loading",
      t0: T0,
      t1: T1,
      channels: [],
      traces: 0,
      error: null,
      progress: {
        stage: "fallback",
        done: 120,
        total: 126,
        elapsed_s: 9,
        eta_s: null,
      },
    },
  })
  await expect(page.locator("[data-history-progress]")).toContainText(
    "正在改由其他來源撈取無資料的測站…"
  )
  await expect(page.locator("[data-history-fetch]")).toContainText("95%")
})

test("符合範圍 sets the window to a ready fetch's range and shows only then", async ({
  page,
}) => {
  await openHistory(page)
  const fit = page.locator("[data-fit-history]")
  await expect(fit).toHaveCount(0)
  for (const done of [10, 60, 120]) {
    await pushNotice(page, {
      type: "history",
      history: {
        state: "loading",
        t0: T0,
        t1: T1,
        channels: [],
        traces: 0,
        error: null,
        progress: {
          stage: "waveforms",
          done,
          total: 126,
          elapsed_s: 3,
          eta_s: 9,
        },
      },
    })
    await expect(page.locator("[data-history-progress]")).toBeVisible()
    await expect(fit).toHaveCount(0)
  }
  await pushNotice(page, { type: "history", history: readyView({ t1: null }) })
  await expect(page.locator("[data-history-summary]")).toBeVisible()
  await expect(fit).toHaveCount(0)
  await pushNotice(page, { type: "history", history: readyView() })
  await expect(fit).toBeVisible()
  await fit.click()
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0: T0, t1: T1 })
})

test("missing and fallback stations show next to the summary, with reasons", async ({
  page,
}) => {
  await openHistory(page)
  await pushNotice(page, { type: "history", history: readyView() })

  await expect(page.locator("[data-history-summary]")).toHaveText(
    "歷史波形 · 3 頻道"
  )
  const missing = page.locator("[data-history-report-missing]")
  await expect(missing).toHaveText("· 1 站無資料")
  await expect(missing).toHaveClass(/text-danger/)
  await expect(page.locator("[data-history-report-fallback]")).toHaveText(
    "· 1 站改由其他來源取得"
  )

  await page.locator("[data-history-report]").click()
  const popover = page.locator("[data-history-report-popover]")
  await expect(popover).toBeVisible()
  await expect(popover).toContainText("撈取結果 · 2/3 站有資料")
  const rows = popover.locator("[data-history-report-row]")
  await expect(rows).toHaveCount(2)
  // Stations without data first.
  await expect(rows.nth(0)).toHaveAttribute(
    "data-history-report-row",
    "TW.YULB"
  )
  await expect(rows.nth(0)).toContainText("無資料")
  await expect(rows.nth(0)).toContainText("Backup (FDSN)")
  await expect(rows.nth(0)).toContainText("無資料（HTTP 204）")
  await expect(rows.nth(0)).toContainText("EarthScope (FDSN)")
  await expect(rows.nth(0)).toContainText("逾時")
  await expect(rows.nth(1)).toHaveAttribute(
    "data-history-report-row",
    "TW.NACB"
  )
  await expect(rows.nth(1)).toContainText("改由 Backup (FDSN) 取得")
  await expect(rows.nth(1)).toContainText("HTTP 500")
  await expect(rows.nth(1)).toContainText("Internal error")

  await page.keyboard.press("Escape")
  await expect(popover).toBeHidden()

  // Every station from its own source: nothing to report.
  await pushNotice(page, {
    type: "history",
    history: readyView({
      report: {
        requested: 1,
        loaded: 1,
        via_fallback: 0,
        missing: 0,
        stations: [],
      },
    }),
  })
  await expect(page.locator("[data-history-summary]")).toBeVisible()
  await expect(page.locator("[data-history-report]")).toHaveCount(0)
})

interface ProbeCall {
  t0: number
  t1: number
}

type ProbeWindow = Window & { __probes?: ProbeCall[] }

/** Counts the page's `probeHistoryRegion` calls, with the window each asked for. */
async function countProbes(page: Page): Promise<() => Promise<ProbeCall[]>> {
  await page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine
    const calls: ProbeCall[] = []
    ;(window as ProbeWindow).__probes = calls
    const probe = engine.probeHistoryRegion.bind(engine)
    engine.probeHistoryRegion = (params) => {
      calls.push({ t0: params.t0, t1: params.t1 })
      return probe(params)
    }
  })
  return () =>
    page.evaluate(() => [...((window as ProbeWindow).__probes ?? [])])
}

/** The catalogue's "pick this time" hook: sets the window, opens the picker. */
async function pickTime(page: Page, t0: number, t1: number): Promise<void> {
  await page.evaluate(
    ({ t0, t1 }) =>
      window.dispatchEvent(
        new CustomEvent("qn:history-pick-time", { detail: { t0, t1 } })
      ),
    { t0, t1 }
  )
}

test("the list picker probes the default region once per window, not on every render", async ({
  page,
}) => {
  // The mock finds no station, so the probe's answer adds nothing. The probe
  // used to run again on every render after that (3,453 calls in 2 s).
  await openHistory(page, "list")
  const probes = await countProbes(page)
  const popover = page.locator("[data-history-stations-popover]")

  // 3,000 s rounds up to the 1 h span, from the whole second: [T0, now].
  const start = Math.floor(T0)
  await pickTime(page, T0, T1)
  await expect(popover).toBeVisible()
  await expect(popover).toHaveAttribute("data-picker-mode", "list")
  await expect.poll(async () => (await probes()).length).toBeGreaterThan(0)
  await page.waitForTimeout(1000)
  const first = await probes()
  expect(first.length).toBeLessThanOrEqual(2)
  for (const call of first) {
    expect(call.t0).toBe(start)
    expect(call.t1).toBeGreaterThan(start)
    expect(call.t1).toBeLessThanOrEqual(start + 3600)
  }

  // Re-renders that change no input probe nothing.
  await page.locator("[data-history-stations-search]").fill("NA")
  await page.locator("[data-history-stations-search]").fill("")
  await page.waitForTimeout(500)
  expect(await probes()).toHaveLength(first.length)

  // Another window probes again, once.
  const t0 = start - 7200
  await pickTime(page, t0, t0 + 600)
  await expect
    .poll(async () => (await probes()).length)
    .toBeGreaterThan(first.length)
  await page.waitForTimeout(1000)
  const second = (await probes()).slice(first.length)
  expect(second.length).toBeLessThanOrEqual(2)
  for (const call of second) {
    expect(call).toEqual({ t0, t1: t0 + 600 })
  }

  // 重新整理測站清單 probes the same window again.
  const before = (await probes()).length
  await popover.getByTitle("重新整理測站清單").click()
  await expect.poll(async () => (await probes()).length).toBeGreaterThan(before)
  await page.waitForTimeout(1000)
  const third = (await probes()).slice(before)
  expect(third.length).toBeLessThanOrEqual(2)
  for (const call of third) {
    expect(call).toEqual({ t0, t1: t0 + 600 })
  }
})

/** `HH:MM:SS` of an epoch in Taipei, the harness's display zone. */
function taipeiClock(epoch: number): string {
  return new Date((Math.floor(epoch) + TAIPEI) * 1000)
    .toISOString()
    .slice(11, 19)
}

/** `YYYY-MM-DD` of an epoch in Taipei. */
function taipeiDate(epoch: number): string {
  return new Date((Math.floor(epoch) + TAIPEI) * 1000)
    .toISOString()
    .slice(0, 10)
}

test("a start time being typed is not overwritten when the window moves; leaving the field applies it", async ({
  page,
}) => {
  await openHistory(page)
  // A loaded window: the query follows it.
  const loaded = Math.floor(FIXTURE_NOW) - 8400
  await pushNotice(page, {
    type: "history",
    history: readyView({ t0: loaded, t1: loaded + 600 }),
  })
  const trigger = page.locator("[data-history-time-trigger]")
  await expect(trigger).toContainText(taipeiClock(loaded))
  await trigger.click()
  const popover = page.locator("[data-history-time-popover]")
  await expect(popover).toBeVisible()
  // One 24 h ISO field (TimeField, phase 7a), in the display zone.
  const input = popover.locator("[data-time-input]")
  await expect(input).toHaveValue(
    `${taipeiDate(loaded)} ${taipeiClock(loaded)}`
  )
  await expect(popover.locator("[data-time-zone]")).toHaveText("UTC+8")
  const [, mm, ss] = taipeiClock(loaded).split(":")

  // Half typed, as a keyboard user types over the field.
  await input.fill(`${taipeiDate(loaded)} 00`)

  // The engine's window moves while the time is half typed: the query
  // follows it, the field being typed in does not.
  await pushNotice(page, {
    type: "history",
    history: {
      state: "loading",
      t0: T0,
      t1: T1,
      channels: [],
      traces: 0,
      error: null,
      progress: null,
    },
  })
  await expect(trigger).toContainText(taipeiClock(T0))
  await expect(input).toHaveValue(`${taipeiDate(loaded)} 00`)

  // Half a time does not read: leaving the field says so and applies
  // nothing.
  await page.keyboard.press("Tab")
  await expect(popover.locator("[data-time-error]")).toBeVisible()
  await expect(trigger).toContainText(taipeiClock(T0))

  // Leaving the field applies what it shows.
  await input.fill(`${taipeiDate(loaded)} 00:${mm}:${ss}`)
  await page.keyboard.press("Tab")
  await expect(popover.locator("[data-time-error]")).toHaveCount(0)
  await expect(trigger).toContainText(`00:${mm}:${ss}`)
  await expect(input).toHaveValue(`${taipeiDate(loaded)} 00:${mm}:${ss}`)
})

test("loading a file leaves the source tab on 歷史; 檔案 shows the file once picked", async ({
  page,
}) => {
  await openHistory(page)
  const history = page.locator("[data-manual-source=history]")
  const file = page.locator("[data-manual-source=file]")
  await expect(history).toHaveAttribute("aria-selected", "true")
  await pushNotice(page, {
    type: "mseed_loaded",
    mseed: {
      files: ["e2e.mseed"],
      channels: [{ net: "TW", sta: "NACB", loc: "", cha: "BHZ" }],
      t0: T0,
      t1: T1,
      traces: 1,
    },
  })
  await expect(page.locator("[data-manual-empty]")).toHaveCount(0)
  // Only the user switches the source: the query bar stays.
  await expect(history).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-history-fetch]")).toBeVisible()
  await expect(page.locator("[data-mseed-summary]")).toHaveCount(0)

  await file.click()
  await expect(file).toHaveAttribute("aria-selected", "true")
  await expect(page.locator("[data-mseed-summary]")).toHaveText(
    "已載入 1 檔 · 1 頻道"
  )
})

test("a fetch where no station loads keeps the error and the report", async ({
  page,
}) => {
  await openHistory(page)
  const failed = readyView()
  await pushNotice(page, {
    type: "history",
    history: {
      ...failed,
      state: "error",
      channels: [],
      traces: 0,
      error: "no waveform data available in this time range",
      report: failed.report
        ? {
            ...failed.report,
            loaded: 0,
            via_fallback: 0,
            missing: 1,
            stations: failed.report.stations.slice(1),
          }
        : null,
    },
  })
  await expect(page.locator("[data-history-error]")).toHaveText(
    "no waveform data available in this time range"
  )
  await expect(page.locator("[data-history-report-missing]")).toHaveText(
    "· 1 站無資料"
  )
  await expect(page.locator("[data-history-report-fallback]")).toHaveCount(0)
})
