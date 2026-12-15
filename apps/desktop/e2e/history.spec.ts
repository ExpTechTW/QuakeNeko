import { expect, test, type Page } from "@playwright/test"

import {
  BUILTIN_SOURCES,
  type HistoryView,
  type MockEngine,
} from "../src/engine/client.ts"
import {
  SOURCES_STORAGE_KEY,
  type DataSourceConfig,
} from "../src/engine/sources.ts"
import {
  blockExternal,
  FIXTURE_NOW,
  pushNotice,
  viewportWindow,
} from "./helpers-shell.ts"

// The manual window's history fetch (撈取歷史). docs/DESIGN.md principle 7:
// only true state. When a fetch finishes, every selected station that got no
// samples, and every station loaded from another source, is reported next to
// "歷史波形 · N 頻道", with station → source → reason in a popover.

// The built-ins as the page used to save them in `qn.sources.v1`, which the
// page imports into the engine once (docs/STATE.md P9).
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

async function openHistory(page: Page): Promise<void> {
  await blockExternal(page)
  await page.addInitScript(
    (entries) => {
      for (const [key, value] of Object.entries(entries)) {
        localStorage.setItem(key, value)
      }
    },
    {
      [SOURCES_STORAGE_KEY]: JSON.stringify([
        { ...DEFAULT_EXPTECH_SOURCE, enabled: false },
        DEFAULT_TAIWAN_SOURCE,
        BACKUP,
      ]),
      "qn.history.selection.v1": JSON.stringify([
        "earthscope-tw-fdsn|TW.NACB",
        "backup|TW.YULB",
      ]),
    }
  )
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

test("a fetch names each source and passes the enabled FDSN sources as fallbacks", async ({
  page,
}) => {
  await openHistory(page)
  // The seeded `qn.sources.v1` reached the engine in the one-time import,
  // and History reads the engine's list.
  await expect
    .poll(() =>
      page.evaluate(() =>
        (window.__QN_ENGINE as MockEngine).configCommands.flatMap((cmd) =>
          cmd.type === "import_legacy"
            ? cmd.sections.flatMap((entry) =>
                entry.section === "sources"
                  ? ((entry.data.sources ?? []) as { id: string }[]).map(
                      (source) => source.id
                    )
                  : []
              )
            : []
        )
      )
    )
    .toEqual(["exptech-studio", "earthscope-tw", "backup"])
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
  await page.locator("[data-history-fetch]").click()
  const fetches = await page.evaluate(
    () => (window.__QN_ENGINE as MockEngine).historyFetches
  )
  expect(fetches).toHaveLength(1)
  expect(fetches[0].targets).toEqual([
    {
      id: "earthscope-tw-fdsn",
      name: "EarthScope (FDSN)",
      protocol: "fdsn",
      endpoint: "https://service.earthscope.org",
      filter: DEFAULT_TAIWAN_SOURCE.filter,
      channels: ["TW.NACB.*.*"],
    },
    {
      id: "backup",
      name: "Backup (FDSN)",
      protocol: "fdsn",
      endpoint: "https://fdsn.backup.example",
      filter: "",
      channels: ["TW.YULB.*.*"],
    },
  ])
  // Configured order; the disabled ExpTech source is left out.
  expect(fetches[0].fallbacks).toEqual([
    {
      id: "earthscope-tw-fdsn",
      name: "EarthScope (FDSN)",
      endpoint: "https://service.earthscope.org",
    },
    {
      id: "backup",
      name: "Backup (FDSN)",
      endpoint: "https://fdsn.backup.example",
    },
  ])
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
  await page.addInitScript(() =>
    localStorage.setItem("qn.history.pickerMode.v2", "list")
  )
  await openHistory(page)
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

  // 重新載入測站清單 probes the same window again.
  const before = (await probes()).length
  await popover.getByTitle("重新載入測站清單").click()
  await expect.poll(async () => (await probes()).length).toBeGreaterThan(before)
  await page.waitForTimeout(1000)
  const third = (await probes()).slice(before)
  expect(third.length).toBeLessThanOrEqual(2)
  for (const call of third) {
    expect(call).toEqual({ t0, t1: t0 + 600 })
  }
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
