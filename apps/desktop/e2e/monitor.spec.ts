import { mkdirSync } from "node:fs"

import { expect, test, type Page } from "@playwright/test"

import {
  DEFAULT_MONITOR_SETTINGS,
  emptyEventItem,
  type AutoEventItem,
  type MockEngine,
  type MonitorCommand,
  type MonitorSettings,
  type MonitorView,
} from "../src/engine/client.ts"
import {
  commands,
  FIXTURE_NOW,
  leftTab,
  modal,
  openShell,
  origin,
  pick,
  pushEvent,
  pushNotice,
  SHOTS,
  TAIPEI,
  topTab,
  viewportWindow,
  waitReady,
  zoned,
} from "./helpers-shell.ts"
import { stationList } from "./helpers-event.ts"

// The auto monitor's page side (docs/DESIGN.md, "Auto monitor"): the top bar
// control and its popover, the settings and what they send, the 自動 list
// with unread tracking, the map circles, and the alert toast. The mock
// engine only records monitor commands; every notice is pushed here.

const shots = `${SHOTS}/monitor-ui`
const MONITOR_KEY = "qn.monitor.v1"

/** 2026-11-10 03:43:20 in Taipei, 5 min 34 s before the fixture's now. */
const AT = zoned(TAIPEI, 2026, 11, 10, 3, 43, 20)

function monitorView(extra: Partial<MonitorView> = {}): MonitorView {
  return {
    state: "running",
    stations_live: 12,
    stations_total: 18,
    last_cycle_at: AT,
    cycle_ms: 820,
    lag_s: 3.2,
    picks_10m: 14,
    events_today: 2,
    error: null,
    replay: null,
    ...extra,
  }
}

function auto(id: string, extra: Partial<AutoEventItem> = {}): AutoEventItem {
  const time = extra.origin?.time ?? AT
  return {
    id,
    status: "open",
    revision: 1,
    created_at: time + 20,
    updated_at: time + 40,
    magnitude: { value: 3.4, type: "ML" },
    picks: 14,
    stations: 8,
    place: null,
    path: `/mock/QuakeNeko/events/auto/${id}.json`,
    ...extra,
    origin: {
      time,
      lat: 23.85,
      lon: 121.6,
      depth_km: 12,
      rms: 0.2,
      quality: "B",
      ...extra.origin,
    },
  }
}

/** Newest first, as the engine sends them: open, open with a place, final, withdrawn. */
const MIXED = [
  auto("qn-a", { revision: 3 }),
  auto("qn-d", {
    origin: {
      time: AT - 900,
      lat: 24.1,
      lon: 121.75,
      depth_km: 8.4,
      rms: 0.3,
      quality: "C",
    },
    magnitude: null,
    place: "花蓮縣秀林鄉",
    picks: 6,
    stations: 4,
  }),
  auto("qn-b", {
    status: "final",
    revision: 5,
    origin: {
      time: AT - 3600,
      lat: 23.3,
      lon: 121.4,
      depth_km: 21.7,
      rms: 0.4,
      quality: "A",
    },
    magnitude: { value: 4.1, type: "ML" },
  }),
  auto("qn-c", {
    status: "withdrawn",
    revision: 2,
    origin: {
      time: AT - 5400,
      lat: 22.9,
      lon: 121.1,
      depth_km: 5,
      rms: null,
      quality: null,
    },
  }),
]

function mixed(id: string): AutoEventItem {
  const found = MIXED.find((item) => item.id === id)
  if (!found) {
    throw new Error(`no event ${id}`)
  }
  return found
}

async function monitorCommands(page: Page): Promise<MonitorCommand[]> {
  return page.evaluate(() => {
    const engine = window.__QN_ENGINE as MockEngine | undefined
    return engine ? [...engine.monitorCommands] : []
  })
}

async function monitorTypes(page: Page): Promise<string[]> {
  return (await monitorCommands(page)).map((cmd) => cmd.type)
}

async function pushMonitor(page: Page, extra: Partial<MonitorView> = {}) {
  await pushNotice(page, { type: "monitor", monitor: monitorView(extra) })
}

async function pushAuto(page: Page, items: AutoEventItem[]) {
  await pushNotice(page, { type: "auto_events", items })
}

async function rowIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-auto]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-auto") ?? "")
    )
}

async function unreadIds(page: Page): Promise<string[]> {
  return page
    .locator("[data-auto][data-auto-unread=true]")
    .evaluateAll((nodes) =>
      nodes.map((node) => node.getAttribute("data-auto") ?? "")
    )
}

function configure(settings: MonitorSettings): MonitorCommand {
  return { type: "monitor_configure", ...settings }
}

test("the LED and label follow each monitor state, after the source control", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const control = page.locator("[data-monitor-control]")
  const led = page.locator("[data-led=monitor]")
  const state = page.locator("[data-monitor-state]")
  const ledColour = () =>
    led.evaluate((node) => getComputedStyle(node).backgroundColor)

  // Nothing reported yet: no state is made up.
  await expect(control).toHaveAttribute("data-state", "unknown")
  await expect(control).toContainText("自動監測")
  await expect(state).toHaveText("—")
  await expect(led).toHaveAttribute("data-tone", "off")

  const source = await page.locator("[data-source-control]").boundingBox()
  const box = await control.boundingBox()
  expect(source && box && box.x >= source.x + source.width).toBe(true)
  expect(box?.height).toBe(22)

  const cases = [
    {
      view: "running",
      word: "運作中",
      tone: "ok",
      colour: "rgb(62, 207, 126)",
    },
    {
      view: "stopped",
      word: "已停止",
      tone: "off",
      colour: "rgb(82, 92, 102)",
    },
    {
      view: "no_data",
      word: "測站不足",
      tone: "warn",
      colour: "rgb(227, 198, 74)",
    },
    { view: "error", word: "錯誤", tone: "danger", colour: "rgb(240, 86, 74)" },
  ] as const
  for (const item of cases) {
    await pushMonitor(page, {
      state: item.view,
      error: item.view === "error" ? "picker failed" : null,
    })
    await expect(control).toHaveAttribute("data-state", item.view)
    await expect(state).toHaveText(item.word)
    await expect(control).toContainText(`自動監測·${item.word}`)
    await expect(led).toHaveAttribute("data-tone", item.tone)
    await expect.poll(ledColour).toBe(item.colour)
    if (item.view === "error") {
      await expect(state).toHaveClass(/text-danger/)
    } else {
      await expect(state).not.toHaveClass(/text-danger/)
    }
  }
})

test("the popover shows the engine's measured values, — for null, the error in danger and a replay", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await openShell(page, { locale: "zh-TW", width: 1280, height: 800 })
  const control = page.locator("[data-monitor-control]")
  const popover = page.locator("[data-monitor-popover]")
  const value = (id: string) => popover.locator(`[data-monitor-value=${id}]`)

  await control.click()
  await expect(popover).toBeVisible()
  await expect(popover.locator("[data-monitor-unreported]")).toHaveText(
    "引擎尚未回報監測狀態"
  )
  for (const id of [
    "stations",
    "last_cycle",
    "cycle_ms",
    "lag",
    "picks_10m",
    "events_today",
  ]) {
    await expect(value(id)).toHaveText("—")
  }
  await expect(popover.locator("[data-monitor-toggle]")).toHaveText("開始")

  await pushMonitor(page)
  await expect(popover.locator("[data-monitor-unreported]")).toHaveCount(0)
  await expect(popover.locator("[data-monitor-popover-state]")).toHaveText(
    "自動監測 · 運作中"
  )
  await expect(popover).toContainText("監測測站")
  await expect(value("stations")).toHaveText("12 / 18")
  await expect(popover).toContainText("上一輪")
  await expect(value("last_cycle")).toHaveText("03:43:20")
  await expect(popover).toContainText("週期耗時")
  await expect(value("cycle_ms")).toHaveText("820 ms")
  await expect(popover).toContainText("延遲")
  await expect(value("lag")).toHaveText("3.2 s")
  await expect(popover).toContainText("近 10 分鐘挑選數")
  await expect(value("picks_10m")).toHaveText("14")
  await expect(popover).toContainText("今日事件數")
  await expect(value("events_today")).toHaveText("2")
  await expect(popover.locator("[data-monitor-error]")).toHaveCount(0)

  // The popover sits above the workbench (MENU_POSITIONER's z-index).
  const onTop = await popover.evaluate((node) => {
    const rect = node.getBoundingClientRect()
    const hit = document.elementFromPoint(
      rect.left + rect.width / 2,
      rect.top + rect.height - 6
    )
    return hit !== null && node.contains(hit)
  })
  expect(onTop).toBe(true)
  // Let the Start → Stop button finish its 120 ms colour transition.
  await page.waitForTimeout(300)
  await page.screenshot({ path: `${shots}/popover-running.png` })

  await pushMonitor(page, {
    state: "stopped",
    last_cycle_at: null,
    cycle_ms: null,
    lag_s: null,
    picks_10m: 0,
    events_today: 0,
  })
  await expect(value("last_cycle")).toHaveText("—")
  await expect(value("cycle_ms")).toHaveText("—")
  await expect(value("lag")).toHaveText("—")
  await expect(value("picks_10m")).toHaveText("0")
  await expect(value("stations")).toHaveText("12 / 18")

  await pushMonitor(page, {
    state: "error",
    error: "PhaseNet: model not found",
  })
  const error = popover.locator("[data-monitor-error]")
  await expect(error).toHaveText("PhaseNet: model not found")
  await expect(error).toHaveClass(/text-danger/)

  // A replay shows its clock and window in the display zone.
  await pushMonitor(page, {
    replay: { t0: AT - 600, t1: AT + 300, now: AT + 75 },
  })
  await expect(popover.locator("[data-monitor-replay]")).toContainText("重播中")
  await expect(popover.locator("[data-monitor-replay-now]")).toHaveText(
    "03:44:35"
  )
  await expect(popover.locator("[data-monitor-replay-window]")).toHaveText(
    "03:33:20–03:48:20"
  )
  await expect(control.locator("[data-monitor-replaying]")).toHaveText("重播中")

  await page.keyboard.press("Escape")
  await expect(popover).toHaveCount(0)
})

test("Start and Stop send monitor_start and monitor_stop", async ({ page }) => {
  await openShell(page, { locale: "zh-TW" })
  await expect.poll(() => monitorTypes(page)).toEqual(["monitor_configure"])
  await page.locator("[data-monitor-control]").click()
  const toggle = page.locator("[data-monitor-popover] [data-monitor-toggle]")

  await pushMonitor(page, { state: "stopped" })
  await expect(toggle).toHaveAttribute("data-monitor-toggle", "start")
  await expect(toggle).toHaveText("開始")
  await toggle.click()
  await expect
    .poll(() => monitorTypes(page))
    .toEqual(["monitor_configure", "monitor_start"])

  await pushMonitor(page, { state: "running" })
  await expect(toggle).toHaveText("停止")
  await toggle.click()
  await expect
    .poll(() => monitorTypes(page))
    .toEqual(["monitor_configure", "monitor_start", "monitor_stop"])

  // Too few stations or an error: the monitor is still on, so it stops.
  for (const state of ["no_data", "error"] as const) {
    await pushMonitor(page, { state })
    await expect(toggle).toHaveAttribute("data-monitor-toggle", "stop")
  }
  // The page waits for the engine: a click alone does not change the state.
  await expect(page.locator("[data-monitor-state]")).toHaveText("錯誤")
})

test("settings are validated, persisted and sent; reload configures, and starts only with autostart", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await expect
    .poll(() => monitorCommands(page))
    .toEqual([configure(DEFAULT_MONITOR_SETTINGS)])

  await page.locator("[data-open=settings]").click()
  const settings = modal(page, "settings")
  const section = settings.locator("[data-monitor-settings]")
  await expect(section).toContainText("自動監測")
  const field = (id: string) => section.locator(`[data-monitor-setting=${id}]`)
  const error = (id: string) =>
    section.locator(`[data-monitor-error-for=${id}]`)
  await expect(section).toContainText("啟動時自動開始")
  await expect(field("autostart")).not.toBeChecked()
  await expect(section).toContainText("通知門檻")
  await expect(field("threshold")).toHaveValue("3")
  await expect(field("threshold")).toHaveAttribute("step", "0.1")
  await expect(section).toContainText("提示音")
  await expect(field("sound")).not.toBeChecked()
  await expect(field("step")).toHaveCount(0)

  await section.locator("[data-monitor-advanced]").click()
  await expect(section.locator("[data-monitor-advanced]")).toHaveText("進階")
  await expect(section).toContainText("週期 (s)")
  await expect(section).toContainText("關聯視窗 (s)")
  await expect(section).toContainText("排除測站")
  await expect(field("step")).toHaveValue("30")
  await expect(field("window")).toHaveValue("3600")
  await expect(field("exclude")).toHaveValue("")

  // An invalid value says why and sends nothing.
  await field("threshold").fill("12")
  await field("threshold").press("Enter")
  await expect(error("threshold")).toHaveText("須介於 0 到 9 之間")
  await expect(field("threshold")).toHaveAttribute("aria-invalid", "true")
  await field("threshold").fill("3.5")
  await expect(error("threshold")).toHaveCount(0)
  await field("threshold").press("Enter")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual(configure({ ...DEFAULT_MONITOR_SETTINGS, notify_magnitude: 3.5 }))

  await field("step").fill("4")
  await field("step").press("Tab")
  await expect(error("step")).toHaveText("須介於 5 到 300 之間")
  // Leaving a valid field applies it (the window still holds two cycles).
  await field("step").fill("60")
  await field("window").fill("100")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ type: "monitor_configure", step_s: 60, window_s: 3600 })
  const before = (await monitorCommands(page)).length
  await field("window").press("Enter")
  await expect(error("window")).toHaveText("至少要是週期的兩倍（120 秒）")
  await page.waitForTimeout(100)
  expect(await monitorCommands(page)).toHaveLength(before)
  await field("window").fill("300")
  await field("window").press("Enter")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ type: "monitor_configure", step_s: 60, window_s: 300 })

  await field("exclude").fill("TW.NACB, bad")
  await field("exclude").press("Enter")
  await expect(error("exclude")).toHaveText("「bad」不是 NET.STA 測站代碼")
  await field("exclude").fill("tw.nacb, IU.TATO")
  await field("exclude").press("Tab")
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ exclude: ["TW.NACB", "IU.TATO"] })

  await field("sound").check()
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toMatchObject({ sound: true, autostart: false })
  await field("autostart").check()
  const saved: MonitorSettings = {
    step_s: 60,
    window_s: 300,
    notify_magnitude: 3.5,
    sound: true,
    autostart: true,
    exclude: ["TW.NACB", "IU.TATO"],
  }
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual(configure(saved))
  const stored = await page.evaluate(
    (key) => JSON.parse(localStorage.getItem(key) ?? "null") as unknown,
    MONITOR_KEY
  )
  expect(stored).toEqual(saved)

  // A typed value that was never confirmed still applies when the dialog closes.
  await field("threshold").fill("4")
  await page.keyboard.press("Escape")
  await expect(settings).toHaveCount(0)
  await expect
    .poll(async () => (await monitorCommands(page)).at(-1))
    .toEqual(configure({ ...saved, notify_magnitude: 4 }))

  await page.reload()
  await waitReady(page)
  await expect
    .poll(() => monitorCommands(page))
    .toEqual([
      configure({ ...saved, notify_magnitude: 4 }),
      { type: "monitor_start" },
    ])

  await page.locator("[data-open=settings]").click()
  await expect(field("threshold")).toHaveValue("4")
  await expect(field("autostart")).toBeChecked()
  await field("autostart").uncheck()
  await page.keyboard.press("Escape")
  await page.reload()
  await waitReady(page)
  await expect
    .poll(() => monitorCommands(page))
    .toEqual([configure({ ...saved, notify_magnitude: 4, autostart: false })])
  await page.waitForTimeout(200)
  expect(await monitorTypes(page)).toEqual(["monitor_configure"])
})

test("the 自動 list: newest first, status chips, unread dots and the tab badge, withdrawn muted", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await openShell(page, { locale: "zh-TW", width: 1280, height: 800 })
  const badge = leftTab(page, "events").locator("[data-auto-badge]")
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  // The withdrawn event is not counted.
  await expect(badge).toHaveText("3")

  await leftTab(page, "events").click()
  const section = page.locator("[data-section=auto]")
  await expect(section).toBeVisible()
  await expect(badge).toHaveCount(0)
  expect(await rowIds(page)).toEqual(["qn-a", "qn-d", "qn-b", "qn-c"])
  // The first section of the tab, its header with the monitor state.
  const first = await page
    .locator("[data-panel=events] [data-section]")
    .first()
    .getAttribute("data-section")
  expect(first).toBe("auto")
  await expect(section.locator("[data-auto-monitor]")).toHaveText("運作中")

  const row = (id: string) => page.locator(`[data-auto=${id}]`)
  await expect(row("qn-a")).toContainText("ML 3.4")
  await expect(row("qn-a")).toContainText("11-10 03:43:20")
  await expect(row("qn-a").locator("[data-auto-place]")).toHaveText(
    "23.85°N 121.60°E"
  )
  await expect(row("qn-a").locator("[data-auto-facts]")).toHaveText(
    "12.0 kmB14/8"
  )
  await expect(row("qn-d").locator("[data-auto-place]")).toHaveText(
    "花蓮縣秀林鄉"
  )
  await expect(row("qn-d")).toContainText("—")
  await expect(row("qn-d").locator("[data-auto-facts]")).toHaveText(
    "8.4 kmC6/4"
  )
  await expect(row("qn-b")).toContainText("ML 4.1")
  await expect(row("qn-a").locator("[data-auto-chip]")).toHaveText("更新中 r3")
  await expect(row("qn-d").locator("[data-auto-chip]")).toHaveText("更新中 r1")
  await expect(row("qn-b").locator("[data-auto-chip]")).toHaveText("定案")
  await expect(row("qn-c").locator("[data-auto-chip]")).toHaveText("撤銷")
  await expect(row("qn-c")).toHaveAttribute("data-status", "withdrawn")
  const opacity = (id: string) =>
    row(id).evaluate((node) => Number(getComputedStyle(node).opacity))
  expect(await opacity("qn-c")).toBeLessThan(0.75)
  expect(await opacity("qn-a")).toBe(1)

  // Arrived since the tab was last viewed: everything but the withdrawn one.
  expect(await unreadIds(page)).toEqual(["qn-a", "qn-d", "qn-b"])
  await expect(row("qn-a").locator("[data-auto-dot=true]")).toBeVisible()
  await page.screenshot({ path: `${shots}/auto-list.png` })

  // Viewed: coming back shows no dots.
  await leftTab(page, "channels").click()
  await expect(badge).toHaveCount(0)
  await leftTab(page, "events").click()
  expect(await unreadIds(page)).toEqual([])

  // A change and a new event while the tab is away.
  await leftTab(page, "channels").click()
  const changed = auto("qn-a", {
    revision: 4,
    magnitude: { value: 3.6, type: "ML" },
  })
  const fresh = auto("qn-e", {
    origin: {
      time: AT + 60,
      lat: 23.6,
      lon: 121.5,
      depth_km: 15,
      rms: 0.2,
      quality: "B",
    },
  })
  const kept = [mixed("qn-d"), mixed("qn-b"), mixed("qn-c")]
  await pushAuto(page, [fresh, changed, ...kept])
  await expect(badge).toHaveText("2")
  await leftTab(page, "events").click()
  await expect(badge).toHaveCount(0)
  expect(await unreadIds(page)).toEqual(["qn-e", "qn-a"])
  await expect(row("qn-a").locator("[data-auto-chip]")).toHaveText("更新中 r4")

  // While the tab is open a new event gets its dot but no badge.
  const later = auto("qn-f", {
    origin: {
      time: AT + 120,
      lat: 23.7,
      lon: 121.4,
      depth_km: 9,
      rms: 0.2,
      quality: "B",
    },
  })
  await pushAuto(page, [later, fresh, changed, ...kept])
  await expect(row("qn-f")).toHaveAttribute("data-auto-unread", "true")
  await page.waitForTimeout(100)
  await expect(badge).toHaveCount(0)

  // The seen revisions persist with the workspace.
  const stored = await page.evaluate(() => {
    const text = localStorage.getItem("qn.workspace.v2")
    return text
      ? (JSON.parse(text) as { autoSeen?: Record<string, number> }).autoSeen
      : null
  })
  expect(stored).toMatchObject({ "qn-a": 4, "qn-e": 1, "qn-f": 1 })

  // Empty: say so, and how to start when the monitor is off.
  await pushAuto(page, [])
  const empty = section.locator("[data-auto-empty]")
  await expect(empty).toContainText("尚無自動事件")
  await expect(empty).not.toContainText("自動監測")
  await pushMonitor(page, { state: "stopped" })
  await expect(empty).toContainText("在上方列的「自動監測」按開始")
})

test("a row opens the automatic event at once, also when the current event is dirty", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await leftTab(page, "events").click()
  const row = (id: string) => page.locator(`[data-auto=${id}]`)
  const autoOpens = async () =>
    (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")

  // An event with the same origin is not the automatic one: only the
  // engine's `auto_id` marks a row as opened.
  await pushEvent(page, {
    revision: 3,
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
  })
  await expect(row("qn-a")).toHaveAttribute("data-opened", "false")

  await row("qn-a").click()
  await expect(modal(page, "confirm")).toHaveCount(0)
  await expect
    .poll(autoOpens)
    .toEqual([{ type: "open_auto_event", id: "qn-a" }])
  await expect(row("qn-a")).toHaveAttribute("data-opened", "false")

  // The engine answers: the automatic event is the current event, no path.
  const t0 = AT - 30
  const t1 = AT + 150
  await pushEvent(page, {
    revision: 7,
    auto_id: "qn-a",
    picks: [pick("TW.NACB..BHZ", "P", AT + 4)],
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
    scope: {
      t0,
      t1,
      channels: ["TW.NACB..BHZ", "TW.NACB..BHN", "TW.NACB..BHE"],
    },
  })
  await expect(row("qn-a")).toHaveAttribute("data-opened", "true")
  await expect(row("qn-b")).toHaveAttribute("data-opened", "false")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0, t1 })

  // Edited: it stays the opened one, and opening another one still sends at
  // once (nothing is discarded: the edited event stays in the workspace).
  await pushEvent(page, {
    revision: 8,
    auto_id: "qn-a",
    dirty: true,
    picks: [
      pick("TW.NACB..BHZ", "P", AT + 4),
      pick("TW.NACB..BHZ", "S", AT + 9),
    ],
    origin: origin({ time: AT, lat: 23.85, lon: 121.6 }),
  })
  await expect(row("qn-a")).toHaveAttribute("data-opened", "true")
  await row("qn-b").click()
  await expect.poll(autoOpens).toEqual([
    { type: "open_auto_event", id: "qn-a" },
    { type: "open_auto_event", id: "qn-b" },
  ])
  await expect(page.locator("[data-confirm]")).toHaveCount(0)
  expect(
    (await commands(page)).filter((cmd) => cmd.type === "save_event")
  ).toHaveLength(0)
  await pushEvent(page, {
    revision: 9,
    current_id: "e2",
    events: [
      {
        ...emptyEventItem("e1", 1),
        auto_id: "qn-a",
        dirty: true,
        n_picks: 2,
      },
    ],
    auto_id: "qn-b",
    origin: origin({ time: AT - 3600, lat: 23.3, lon: 121.4 }),
    scope: { t0: AT - 3630, t1: AT - 3450, channels: ["TW.NACB..BHZ"] },
  })
  await expect(row("qn-b")).toHaveAttribute("data-opened", "true")
  await expect(row("qn-a")).toHaveAttribute("data-opened", "false")
  await expect
    .poll(() => viewportWindow(page))
    .toEqual({ kind: "fixed", t0: AT - 3630, t1: AT - 3450 })
  const list = page.locator("[data-event-panel] [data-event-row]")
  await expect(list).toHaveCount(2)
  await expect(list.nth(0)).toHaveAttribute("data-dirty", "true")

  // A new event (or any other open) clears it, and no row stays marked.
  await pushEvent(page, { revision: 10, auto_id: null })
  await expect(page.locator("[data-auto][data-opened=true]")).toHaveCount(0)
})

async function autoFeatures(page: Page) {
  return page.evaluate(() => {
    const map = window.__QN_MAP
    const found = new Map<
      string,
      { status: string; newest: boolean; opened: boolean }
    >()
    for (const feature of map?.querySourceFeatures("auto") ?? []) {
      const id = feature.properties?.id
      if (typeof id === "string") {
        found.set(id, {
          status: String(feature.properties?.status),
          newest: feature.properties?.newest === true,
          opened: feature.properties?.opened === true,
        })
      }
    }
    return Object.fromEntries([...found].sort(([a], [b]) => a.localeCompare(b)))
  })
}

test("the map draws the last 24 h of automatic events, withdrawn hidden, and a click opens one", async ({
  page,
}) => {
  mkdirSync(shots, { recursive: true })
  await page.emulateMedia({ reducedMotion: "reduce" })
  await openShell(page, { locale: "zh-TW", width: 1600, height: 1000 })
  await pushMonitor(page)
  await pushNotice(page, { type: "stations", stations: stationList() })
  const day = 86_400
  await pushAuto(page, [
    auto("m-new", {
      revision: 2,
      origin: {
        time: FIXTURE_NOW - 60,
        lat: 24.0,
        lon: 121.95,
        depth_km: 10,
        rms: 0.2,
        quality: "B",
      },
      magnitude: { value: 4.4, type: "ML" },
    }),
    auto("m-gone", {
      status: "withdrawn",
      origin: {
        time: FIXTURE_NOW - 600,
        lat: 23.2,
        lon: 121.0,
        depth_km: 10,
        rms: 0.2,
        quality: "B",
      },
    }),
    auto("m-final", {
      status: "final",
      origin: {
        time: FIXTURE_NOW - 2 * 3600,
        lat: 23.45,
        lon: 121.62,
        depth_km: 15,
        rms: 0.2,
        quality: "A",
      },
      magnitude: { value: 3.8, type: "ML" },
    }),
    auto("m-open", {
      origin: {
        time: FIXTURE_NOW - 23 * 3600,
        lat: 24.3,
        lon: 121.2,
        depth_km: 7,
        rms: 0.2,
        quality: "C",
      },
      magnitude: { value: 2.9, type: "ML" },
    }),
    auto("m-old", {
      status: "final",
      origin: {
        time: FIXTURE_NOW - day - 600,
        lat: 22.8,
        lon: 120.9,
        depth_km: 9,
        rms: 0.2,
        quality: "B",
      },
    }),
  ])
  await topTab(page, "map").click()
  await page.waitForFunction(
    () => window.__QN_MAP?.isStyleLoaded() === true,
    null,
    {
      timeout: 20_000,
    }
  )
  await expect
    .poll(() => autoFeatures(page), { timeout: 15_000 })
    .toEqual({
      "m-final": { status: "final", newest: false, opened: false },
      "m-new": { status: "open", newest: true, opened: false },
      "m-open": { status: "open", newest: false, opened: false },
    })
  await page.evaluate(() =>
    window.__QN_MAP?.jumpTo({ center: [121.4, 23.85], zoom: 7.2 })
  )
  await page.waitForFunction(() => window.__QN_MAP?.isMoving() === false)
  await page.waitForTimeout(300)
  await page.screenshot({ path: `${shots}/map-auto.png` })

  // A click on a circle does what a click on its row does.
  const point = await page.evaluate(() => {
    const at = window.__QN_MAP?.project([121.62, 23.45])
    return at ? { x: at.x, y: at.y } : null
  })
  const canvas = await page.locator("[data-map] canvas").boundingBox()
  if (!point || !canvas) {
    throw new Error("map is not on screen")
  }
  await page.mouse.move(canvas.x + point.x, canvas.y + point.y)
  await expect(page.locator("[data-map-tip=auto]")).toContainText("ML 3.8")
  await expect(page.locator("[data-map-tip=auto]")).toContainText("定案")
  await page.mouse.click(canvas.x + point.x, canvas.y + point.y)
  await expect
    .poll(async () =>
      (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")
    )
    .toEqual([{ type: "open_auto_event", id: "m-final" }])

  // Once the engine has opened it, its circle gets the accent ring.
  await pushEvent(page, {
    revision: 4,
    auto_id: "m-final",
    origin: origin({ time: FIXTURE_NOW - 2 * 3600, lat: 23.45, lon: 121.62 }),
  })
  await expect
    .poll(async () => (await autoFeatures(page))["m-final"]?.opened)
    .toBe(true)
  await expect
    .poll(async () => (await autoFeatures(page))["m-new"]?.opened)
    .toBe(false)

  // A later list replaces the circles; a newly withdrawn event leaves.
  await pushAuto(page, [
    auto("m-new", {
      status: "withdrawn",
      revision: 3,
      origin: {
        time: FIXTURE_NOW - 60,
        lat: 24.0,
        lon: 121.95,
        depth_km: 10,
        rms: 0.2,
        quality: "B",
      },
    }),
    auto("m-final", {
      status: "final",
      origin: {
        time: FIXTURE_NOW - 2 * 3600,
        lat: 23.45,
        lon: 121.62,
        depth_km: 15,
        rms: 0.2,
        quality: "A",
      },
    }),
  ])
  await expect
    .poll(() => autoFeatures(page))
    .toEqual({ "m-final": { status: "final", newest: true, opened: true } })
})

test("a monitor alert raises a toast in the harness that opens the event; other notices do not", async ({
  page,
}) => {
  await openShell(page, { locale: "zh-TW" })
  const toasts = page.locator("[data-monitor-toast]")
  await pushMonitor(page)
  await pushAuto(page, MIXED)
  await pushMonitor(page, { events_today: 3 })
  await pushEvent(page, { revision: 2 })
  await page.waitForTimeout(200)
  await expect(toasts).toHaveCount(0)

  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
  const first = page.locator("[data-monitor-toast=qn-a]")
  await expect(first).toBeVisible()
  await expect(first).toContainText("M3.4 自動定位")
  await expect(first).toContainText("23.85°N 121.60°E · 深 12 km · 03:43:20")

  const placed = auto("qn-p", {
    magnitude: { value: 5.1, type: "ML" },
    place: "花蓮縣秀林鄉",
    origin: {
      time: AT + 30,
      lat: 24.1,
      lon: 121.7,
      depth_km: 21.6,
      rms: 0.2,
      quality: "A",
    },
  })
  await pushNotice(page, { type: "monitor_alert", event: placed })
  await expect(toasts).toHaveCount(2)
  const second = page.locator("[data-monitor-toast=qn-p]")
  await expect(second).toContainText("M5.1 自動定位")
  await expect(second).toContainText("花蓮縣秀林鄉 · 深 22 km · 03:43:50")

  // ✕ dismisses without opening.
  await second.locator("[data-monitor-toast-close]").click()
  await expect(second).toHaveCount(0)
  // A click opens the event (no confirm: the event is clean).
  await first.locator("[data-monitor-toast-open]").click()
  await expect(toasts).toHaveCount(0)
  await expect
    .poll(async () =>
      (await commands(page)).filter((cmd) => cmd.type === "open_auto_event")
    )
    .toEqual([{ type: "open_auto_event", id: "qn-a" }])

  // The engine alerts once per event; a repeated notice is not a new alert.
  await pushNotice(page, { type: "monitor_alert", event: mixed("qn-a") })
  await page.waitForTimeout(200)
  await expect(toasts).toHaveCount(0)
})
